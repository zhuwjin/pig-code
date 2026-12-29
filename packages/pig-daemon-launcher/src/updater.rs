//! GitHub Releases update checker and atomic archive installer for `pig-daemon`.

use std::cmp::Ordering;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::process::stop_managed;
use crate::resolve::{
    archive_ext, choose_install_dir, daemon_binary_name, find_daemon_binary,
    is_allowed_archive_binary, normalize_version_string, platform_key, probe_installed_version,
    write_version_meta,
};
use crate::{DaemonInstallResult, DaemonUpdateInfo};

/// Default GitHub repository hosting `pig-daemon` releases.
pub(crate) const DEFAULT_RELEASE_REPO: &str = "zhuwjin/pig-code";

const USER_AGENT: &str = "pig-code-desktop-daemon-updater/0.1";

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    size: u64,
    browser_download_url: String,
}

fn build_http_client(timeout_secs: u64) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|err| format!("Failed to initialize HTTP client: {err}"))
}

fn http_get_text_with_retry(
    client: &reqwest::blocking::Client,
    url: &str,
    attempts: usize,
) -> Result<String, String> {
    let mut last_err = String::new();
    for attempt in 0..attempts.max(1) {
        match client
            .get(url)
            .header("Accept", "application/vnd.github+json")
            .send()
        {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    match resp.text() {
                        Ok(body) => return Ok(body),
                        Err(err) => last_err = format!("Failed reading response body: {err}"),
                    }
                } else {
                    last_err = format!("HTTP {status} from {url}");
                    // Don't retry client errors like 404 or 403 rate limit.
                    if status.as_u16() >= 400 && status.as_u16() < 500 && status.as_u16() != 429 {
                        break;
                    }
                }
            }
            Err(err) => {
                last_err = format!("Network request failed: {err}");
            }
        }
        if attempt + 1 < attempts {
            std::thread::sleep(Duration::from_millis(400 * (attempt as u64 + 1)));
        }
    }
    Err(last_err)
}

fn expected_asset_names(plat: &str, ext: &str) -> Vec<String> {
    let mut names = vec![format!("pig-daemon-{plat}.{ext}")];
    if plat == "windows-x64" {
        names.push(format!("pig-daemon-windows-x86_64.{ext}"));
    } else if plat == "linux-x64" {
        names.push(format!("pig-daemon-linux-x86_64.{ext}"));
    }
    names
}

pub(crate) fn parse_sha256sums(contents: &str, target_asset: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == target_asset && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn parse_semver_tuple(raw: &str) -> Option<(u64, u64, u64)> {
    let normalized = normalize_version_string(raw);
    let core = normalized.split('-').next()?.split('+').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

/// Returns `true` when `latest` is newer than `current` (or `current` is unknown).
pub(crate) fn is_newer_version(current: Option<&str>, latest: &str) -> bool {
    let Some(cur) = current.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let cur_norm = normalize_version_string(cur);
    let lat_norm = normalize_version_string(latest);
    if cur_norm == lat_norm {
        return false;
    }
    match (parse_semver_tuple(&cur_norm), parse_semver_tuple(&lat_norm)) {
        (Some(a), Some(b)) => matches!(b.cmp(&a), Ordering::Greater),
        _ => true,
    }
}

fn validate_repo_slug(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_matches('/');
    let mut parts = trimmed.split('/');
    let Some(owner) = parts.next() else {
        return Err("Invalid GitHub repository slug".to_string());
    };
    let Some(repo) = parts.next() else {
        return Err("Invalid GitHub repository slug".to_string());
    };
    if parts.next().is_some()
        || owner.is_empty()
        || repo.is_empty()
        || !owner
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        || !repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!("Invalid GitHub repository slug: {raw}"));
    }
    Ok(format!("{owner}/{repo}"))
}

/// Checks GitHub Releases for the latest `pig-daemon` archive matching the current platform.
pub(crate) fn check_update(repo: Option<String>) -> DaemonUpdateInfo {
    let resolved = find_daemon_binary();
    let installed = resolved.is_some();
    let current_version = resolved
        .as_ref()
        .and_then(|r| probe_installed_version(&r.path));

    let raw_repo = repo
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("PIG_DAEMON_RELEASE_REPO").ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_RELEASE_REPO.to_string());

    let slug = match validate_repo_slug(&raw_repo) {
        Ok(s) => s,
        Err(err) => {
            return DaemonUpdateInfo::err(installed, current_version, err);
        }
    };

    let client = match build_http_client(30) {
        Ok(c) => c,
        Err(err) => return DaemonUpdateInfo::err(installed, current_version, err),
    };

    let api_url = format!("https://api.github.com/repos/{slug}/releases?per_page=20");
    let body = match http_get_text_with_retry(&client, &api_url, 3) {
        Ok(b) => b,
        Err(err) => return DaemonUpdateInfo::err(installed, current_version, err),
    };

    let releases: Vec<GithubRelease> = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(err) => {
            return DaemonUpdateInfo::err(
                installed,
                current_version,
                format!("Failed to parse GitHub releases response: {err}"),
            );
        }
    };

    let plat = platform_key();
    let ext = archive_ext();
    let candidates = expected_asset_names(&plat, ext);

    for release in releases.into_iter().filter(|r| !r.draft) {
        let Some(asset) = candidates
            .iter()
            .find_map(|name| release.assets.iter().find(|a| a.name == *name))
        else {
            continue;
        };

        let sha256 = release
            .assets
            .iter()
            .find(|a| a.name == "pig-daemon-SHA256SUMS.txt" || a.name == "SHA256SUMS.txt")
            .and_then(|sum_asset| {
                http_get_text_with_retry(&client, &sum_asset.browser_download_url, 2).ok()
            })
            .and_then(|sums| parse_sha256sums(&sums, &asset.name));

        let latest_version = normalize_version_string(&release.tag_name);
        let update_available = !installed || is_newer_version(current_version.as_deref(), &latest_version);

        return DaemonUpdateInfo {
            ok: true,
            error: None,
            installed,
            current_version,
            latest_version: Some(latest_version),
            tag_name: Some(release.tag_name),
            update_available,
            asset_name: Some(asset.name.clone()),
            asset_size: Some(asset.size as f64),
            download_url: Some(asset.browser_download_url.clone()),
            sha256,
            release_url: if release.html_url.is_empty() {
                None
            } else {
                Some(release.html_url)
            },
            published_at: release.published_at,
        };
    }

    DaemonUpdateInfo::err(
        installed,
        current_version,
        format!(
            "No published pig-daemon release asset ({}) was found in {slug}.",
            candidates[0]
        ),
    )
}

fn validate_download_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.starts_with("https://")
        || trimmed.starts_with("http://127.0.0.1")
        || trimmed.starts_with("http://localhost")
    {
        return Ok(());
    }
    Err("Download URL must use https://".to_string())
}

fn download_file_with_sha256(
    client: &reqwest::blocking::Client,
    url: &str,
    dest: &Path,
    attempts: usize,
) -> Result<String, String> {
    let mut last_err = String::new();
    for attempt in 0..attempts.max(1) {
        match client.get(url).send() {
            Ok(mut resp) => {
                let status = resp.status();
                if !status.is_success() {
                    last_err = format!("Download failed with HTTP {status}");
                    if status.as_u16() >= 400 && status.as_u16() < 500 && status.as_u16() != 429 {
                        break;
                    }
                } else {
                    let mut out = File::create(dest)
                        .map_err(|err| format!("Failed creating temp file {}: {err}", dest.display()))?;
                    let mut hasher = Sha256::new();
                    let mut buf = [0u8; 64 * 1024];
                    let mut io_ok = true;
                    loop {
                        match resp.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                hasher.update(&buf[..n]);
                                if let Err(err) = out.write_all(&buf[..n]) {
                                    last_err = format!("Failed writing archive: {err}");
                                    io_ok = false;
                                    break;
                                }
                            }
                            Err(err) => {
                                last_err = format!("Download interrupted: {err}");
                                io_ok = false;
                                break;
                            }
                        }
                    }
                    if io_ok {
                        out.flush()
                            .map_err(|err| format!("Failed flushing archive: {err}"))?;
                        return Ok(hex::encode(hasher.finalize()));
                    }
                }
            }
            Err(err) => {
                last_err = format!("Download request failed: {err}");
            }
        }
        let _ = std::fs::remove_file(dest);
        if attempt + 1 < attempts {
            std::thread::sleep(Duration::from_millis(600 * (attempt as u64 + 1)));
        }
    }
    Err(last_err)
}

fn safe_extract_filename(entry_path: &Path) -> Option<String> {
    let mut normal_components = Vec::new();
    for comp in entry_path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => normal_components.push(part),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    let file_name = normal_components.last()?.to_str()?;
    if is_allowed_archive_binary(file_name) {
        Some(file_name.to_string())
    } else {
        None
    }
}

pub(crate) fn extract_archive_binaries(
    archive_path: &Path,
    stage_dir: &Path,
    is_zip: bool,
) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(stage_dir)
        .map_err(|err| format!("Failed to create staging directory: {err}"))?;
    let mut extracted = Vec::new();

    if is_zip {
        let file = File::open(archive_path)
            .map_err(|err| format!("Failed opening zip archive: {err}"))?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|err| format!("Invalid zip archive: {err}"))?;
        for idx in 0..archive.len() {
            let mut entry = archive
                .by_index(idx)
                .map_err(|err| format!("Failed reading zip entry: {err}"))?;
            if entry.is_dir() {
                continue;
            }
            let Some(enclosed) = entry.enclosed_name() else {
                continue;
            };
            let Some(file_name) = safe_extract_filename(&enclosed) else {
                continue;
            };
            let target = stage_dir.join(&file_name);
            let mut out = File::create(&target)
                .map_err(|err| format!("Failed creating staged file {file_name}: {err}"))?;
            std::io::copy(&mut entry, &mut out)
                .map_err(|err| format!("Failed extracting {file_name}: {err}"))?;
            extracted.push(file_name);
        }
    } else {
        let file = File::open(archive_path)
            .map_err(|err| format!("Failed opening tar.gz archive: {err}"))?;
        let gz = flate2::read::GzDecoder::new(file);
        let mut archive = tar::Archive::new(gz);
        let entries = archive
            .entries()
            .map_err(|err| format!("Invalid tar.gz archive: {err}"))?;
        for entry_res in entries {
            let mut entry = entry_res.map_err(|err| format!("Failed reading tar entry: {err}"))?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let entry_path = entry
                .path()
                .map_err(|err| format!("Invalid tar entry path: {err}"))?;
            let Some(file_name) = safe_extract_filename(&entry_path) else {
                continue;
            };
            let target = stage_dir.join(&file_name);
            let mut out = File::create(&target)
                .map_err(|err| format!("Failed creating staged file {file_name}: {err}"))?;
            std::io::copy(&mut entry, &mut out)
                .map_err(|err| format!("Failed extracting {file_name}: {err}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755));
            }
            extracted.push(file_name);
        }
    }

    if !extracted
        .iter()
        .any(|name| name.eq_ignore_ascii_case(daemon_binary_name()))
    {
        return Err(format!(
            "Archive did not contain expected binary `{}`",
            daemon_binary_name()
        ));
    }
    Ok(extracted)
}

fn replace_binary_atomically(staged: &Path, dest: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(staged, std::fs::Permissions::from_mode(0o755));
        std::fs::rename(staged, dest).map_err(|err| {
            format!(
                "Failed installing {} to {}: {err}",
                staged.display(),
                dest.display()
            )
        })
    }
    #[cfg(windows)]
    {
        let backup = dest.with_extension("exe.old");
        let _ = std::fs::remove_file(&backup);
        let had_existing = dest.exists();
        if had_existing {
            std::fs::rename(dest, &backup).map_err(|err| {
                format!(
                    "Cannot replace {} because it is currently in use ({err}). Stop any externally running pig-daemon and try again.",
                    dest.display()
                )
            })?;
        }
        if let Err(err) = std::fs::rename(staged, dest) {
            if had_existing {
                let _ = std::fs::rename(&backup, dest);
            }
            return Err(format!("Failed moving new binary into {}: {err}", dest.display()));
        }
        let _ = std::fs::remove_file(&backup);
        Ok(())
    }
}

struct TempCleanup {
    paths: Vec<PathBuf>,
}

impl Drop for TempCleanup {
    fn drop(&mut self) {
        for path in &self.paths {
            if path.is_dir() {
                let _ = std::fs::remove_dir_all(path);
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// Downloads, verifies, extracts, and installs `pig-daemon` (plus platform sandbox helper).
pub(crate) fn install_or_update(
    download_url: String,
    expected_sha256: Option<String>,
    expected_version: Option<String>,
) -> DaemonInstallResult {
    if let Err(err) = validate_download_url(&download_url) {
        return DaemonInstallResult::err(err);
    }

    let install_dir = choose_install_dir();
    if let Err(err) = std::fs::create_dir_all(&install_dir) {
        return DaemonInstallResult::err(format!(
            "Failed to create install directory {}: {err}",
            install_dir.display()
        ));
    }

    let pid = std::process::id();
    let archive_path = install_dir.join(format!(".pig-daemon-download-{pid}.tmp"));
    let stage_dir = install_dir.join(format!(".pig-daemon-stage-{pid}"));
    let _cleanup = TempCleanup {
        paths: vec![archive_path.clone(), stage_dir.clone()],
    };

    let client = match build_http_client(300) {
        Ok(c) => c,
        Err(err) => return DaemonInstallResult::err(err),
    };

    let actual_sha = match download_file_with_sha256(&client, &download_url, &archive_path, 3) {
        Ok(sha) => sha,
        Err(err) => return DaemonInstallResult::err(err),
    };

    if let Some(expected) = expected_sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !actual_sha.eq_ignore_ascii_case(expected) {
            return DaemonInstallResult::err(format!(
                "SHA-256 verification failed (expected {expected}, got {actual_sha})"
            ));
        }
    }

    let is_zip = download_url.to_ascii_lowercase().ends_with(".zip") || cfg!(windows);
    let extracted_files = match extract_archive_binaries(&archive_path, &stage_dir, is_zip) {
        Ok(files) => files,
        Err(err) => return DaemonInstallResult::err(err),
    };

    // Stop our own managed daemon before replacing binaries on disk.
    stop_managed(None);

    for file_name in &extracted_files {
        let staged = stage_dir.join(file_name);
        let dest = install_dir.join(file_name);
        if let Err(err) = replace_binary_atomically(&staged, &dest) {
            return DaemonInstallResult::err(err);
        }
    }

    let main_bin = install_dir.join(daemon_binary_name());
    let resolved_version = expected_version
        .as_deref()
        .map(normalize_version_string)
        .filter(|s| !s.is_empty())
        .or_else(|| probe_installed_version(&main_bin));

    if let Some(ref version) = resolved_version {
        write_version_meta(&main_bin, version);
    }

    DaemonInstallResult {
        ok: true,
        error: None,
        path: Some(main_bin.to_string_lossy().into_owned()),
        install_dir: Some(install_dir.to_string_lossy().into_owned()),
        version: resolved_version,
        installed_files: extracted_files,
    }
}
