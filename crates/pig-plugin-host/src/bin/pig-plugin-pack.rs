use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pig_plugin_host::package::{PackageApp, PackageContents, SecretKey, build, certify};
use pig_plugin_host::runtime::{EngineLimits, HostChannel, PluginEngine};
use pig_protocol::{
    PLUGIN_PROTOCOL_VERSION, PLUGIN_SERVICES_PROTOCOL_VERSION, PluginEnvelope, PluginHello,
    PluginMessageKind, PluginStream,
};
use sha2::{Digest as _, Sha256};

fn usage() -> ! {
    eprintln!(
        "Usage: pig-plugin-pack --dir <plugin-dir> --root-key <root.secret> --release-key <release.secret> --output <out.pigpkg> [--scope <glob>] [--days <days>]"
    );
    std::process::exit(2);
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let mut entries = fs::read_dir(dir)
        .map_err(|error| format!("read {}: {error}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("iterate {}: {error}", dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') || name_str == "node_modules" {
            continue;
        }
        if path.is_dir() {
            collect_files(root, &path, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = fs::read(&path)
                .map_err(|error| format!("read {}: {error}", path.display()))?;
            out.push((rel, bytes));
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut dir: Option<PathBuf> = None;
    let mut root_key_path: Option<PathBuf> = None;
    let mut release_key_path: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut scope = "com.pigcode.*".to_string();
    let mut days: u64 = 3650;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dir" => {
                i += 1;
                dir = args.get(i).map(PathBuf::from);
            }
            "--root-key" => {
                i += 1;
                root_key_path = args.get(i).map(PathBuf::from);
            }
            "--release-key" => {
                i += 1;
                release_key_path = args.get(i).map(PathBuf::from);
            }
            "--output" | "-o" => {
                i += 1;
                output = args.get(i).map(PathBuf::from);
            }
            "--scope" => {
                i += 1;
                if let Some(value) = args.get(i) {
                    scope = value.clone();
                }
            }
            "--days" => {
                i += 1;
                if let Some(value) = args.get(i) {
                    days = value.parse().unwrap_or(3650);
                }
            }
            _ => usage(),
        }
        i += 1;
    }

    let (Some(dir), Some(root_key_path), Some(release_key_path), Some(output)) =
        (dir, root_key_path, release_key_path, output)
    else {
        usage();
    };

    let manifest_raw = fs::read_to_string(dir.join("pig-plugin.json"))
        .unwrap_or_else(|error| panic!("read pig-plugin.json: {error}"));
    let manifest: serde_json::Value = serde_json::from_str(&manifest_raw)
        .unwrap_or_else(|error| panic!("parse pig-plugin.json: {error}"));
    let id = manifest["id"]
        .as_str()
        .expect("pig-plugin.json missing string id")
        .to_string();
    let name = manifest["name"]
        .as_str()
        .or_else(|| manifest["name"]["en"].as_str())
        .or_else(|| {
            manifest["name"]
                .as_object()
                .and_then(|map| map.values().next().and_then(|v| v.as_str()))
        })
        .expect("pig-plugin.json missing name")
        .to_string();
    let version = manifest["version"]
        .as_str()
        .expect("pig-plugin.json missing version")
        .to_string();
    let build_num = manifest["build"]
        .as_u64()
        .expect("pig-plugin.json missing build");

    let root_raw = fs::read_to_string(&root_key_path)
        .unwrap_or_else(|error| panic!("read {}: {error}", root_key_path.display()));
    let release_raw = fs::read_to_string(&release_key_path)
        .unwrap_or_else(|error| panic!("read {}: {error}", release_key_path.display()));
    let root = SecretKey::from_base64(&root_raw).expect("parse root secret key");
    let release = SecretKey::from_base64(&release_raw).expect("parse release secret key");

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_secs();
    let cert = certify(
        &root,
        &release.public(),
        &[scope],
        now.saturating_sub(60),
        now + days * 86_400,
    );

    let mut assets = Vec::new();
    collect_files(&dir, &dir, &mut assets).expect("collect plugin assets");
    let bytes = build(
        &PackageContents {
            app: PackageApp {
                id: id.clone(),
                name,
                version: version.clone(),
                build: build_num,
            },
            assets,
        },
        &release,
        &cert,
    )
    .expect("build signed .pigpkg");

    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).expect("create output directory");
    }
    fs::write(&output, &bytes).expect("write .pigpkg");

    // Self-verify the signed package against the root public key and full PluginRegistry rules.
    let verify_dir = env::temp_dir().join(format!("pig-plugin-pack-verify-{}", std::process::id()));
    let _ = fs::remove_dir_all(&verify_dir);
    fs::create_dir_all(&verify_dir).expect("create verify temp dir");
    let root_pub_path = verify_dir.join("root.pub");
    fs::write(&root_pub_path, format!("{}\n", root.public().to_base64())).expect("write temp root.pub");
    let verified = pig_plugin_host::loader::load_verified(&output, &root_pub_path, &verify_dir)
        .unwrap_or_else(|error| {
            let _ = fs::remove_dir_all(&verify_dir);
            panic!("self-verify load_verified failed: {error}");
        });
    let mut registry = pig_core::plugins::PluginRegistry::new(verify_dir.clone());
    let snapshot = registry.sync(vec![pig_protocol::PluginPackageSource {
        root: verified.assets,
        source: pig_protocol::PluginSource::User,
    }]);
    let _ = fs::remove_dir_all(&verify_dir);
    if !snapshot.errors.is_empty() || snapshot.packages.is_empty() {
        panic!(
            "self-verify failed: packages={}, errors={:?}",
            snapshot.packages.len(),
            snapshot.errors
        );
    }

    if let Some(backend_source) = verified.backend {
        verify_backend_lifecycle(&id, &backend_source);
    }

    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    println!(
        "{}",
        serde_json::json!({
            "id": id,
            "version": version,
            "build": build_num,
            "output": output,
            "size": bytes.len(),
            "sha256": sha256,
            "digest": format!("sha256:{sha256}"),
            "rootPublicKey": root.public().to_base64(),
        })
    );
}

fn verify_backend_lifecycle(plugin_id: &str, source: &str) {
    let instance = format!("verify:{plugin_id}");
    let epoch = 1u64;
    let generation = 1u64;
    let host = HostChannel::new();
    host.set_params(
        serde_json::json!({
            "plugin": {
                "instance": instance,
                "epoch": epoch,
                "generation": generation,
                "protocol": PLUGIN_PROTOCOL_VERSION,
                "servicesProtocol": PLUGIN_SERVICES_PROTOCOL_VERSION,
                "locale": "en",
                "package": {
                    "id": plugin_id,
                    "digest": "sha256:verify",
                },
                "resourcePrefix": format!("plugin://{plugin_id}/verify/"),
            }
        })
        .as_object()
        .expect("plugin params")
        .clone(),
    );

    let (tx, rx) = mpsc::channel::<PluginEnvelope>();
    host.handle("plugin.protocol", move |call| {
        let envelope: PluginEnvelope = serde_json::from_value(call.data().clone())
            .unwrap_or_else(|error| panic!("invalid plugin envelope from backend: {error}"));
        envelope
            .validate()
            .unwrap_or_else(|error| panic!("plugin envelope validation failed: {}", error.message));
        let _ = tx.send(envelope);
    });

    let engine = PluginEngine::start(
        source.to_string(),
        host.clone(),
        EngineLimits::default(),
        |error| panic!("backend QuickJS error during self-verify: {error}"),
    )
    .expect("start backend QuickJS engine");

    let hello_env = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("backend did not send lifecycle.hello");
    assert_eq!(hello_env.kind, PluginMessageKind::LifecycleHello);
    let hello: PluginHello =
        serde_json::from_value(hello_env.body).expect("invalid lifecycle.hello body");
    let negotiation = hello.negotiate("en").expect("lifecycle.hello negotiation failed");

    let start_env = PluginEnvelope::new(
        PluginMessageKind::LifecycleStart,
        &instance,
        epoch,
        PluginStream::Lifecycle,
        1,
        generation,
        serde_json::to_value(negotiation).expect("serialize negotiation"),
    );
    host.send("plugin.protocol", serde_json::to_value(start_env).unwrap())
        .expect("send lifecycle.start");

    let ready_env = loop {
        let env = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("backend did not send lifecycle.ready");
        if env.kind == PluginMessageKind::LifecycleReady {
            break env;
        }
    };
    assert_eq!(ready_env.stream, PluginStream::Lifecycle);

    let health_token = 42u64;
    let health_env = PluginEnvelope::new(
        PluginMessageKind::LifecycleHealth,
        &instance,
        epoch,
        PluginStream::Lifecycle,
        2,
        generation,
        serde_json::json!({ "token": health_token }),
    );
    host.send("plugin.protocol", serde_json::to_value(health_env).unwrap())
        .expect("send lifecycle.health");

    let health_reply = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("backend did not reply to lifecycle.health");
    assert_eq!(health_reply.kind, PluginMessageKind::LifecycleHealth);
    assert_eq!(
        health_reply
            .body
            .get("token")
            .and_then(serde_json::Value::as_u64),
        Some(health_token),
        "backend lifecycle.health reply token mismatch"
    );

    let stop_env = PluginEnvelope::new(
        PluginMessageKind::LifecycleStop,
        &instance,
        epoch,
        PluginStream::Lifecycle,
        3,
        generation,
        serde_json::json!({}),
    );
    let _ = host.send("plugin.protocol", serde_json::to_value(stop_env).unwrap());
    drop(engine);
}
