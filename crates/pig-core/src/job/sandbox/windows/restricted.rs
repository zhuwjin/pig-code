//! Windows degraded model-bash sandbox backed by `WRITE_RESTRICTED` Restricted
//! Tokens, Low Mandatory Integrity Level (`S-1-16-4096`), per-root capability
//! SIDs, container-only `FILE_DELETE_CHILD` deny, and a `KILL_ON_JOB_CLOSE`
//! Job Object.
//!
//! Used **only** when Windows PSEC (MXC) is unavailable AND the user has
//! explicitly opted into `[sandbox] allow_degraded = true`. Requires no
//! administrator privileges and creates no Windows user accounts.
//!
//! Security properties and documented boundaries (`SandboxEnforcement::Partial`):
//! - Enforces kernel-level write & delete confinement for PowerShell / cmd
//!   subprocesses (`ReadOnly`: no writable grants; `WorkspaceWrite`: standing
//!   workspace grant + revocable per-launch private temp directory).
//! - Blocks cross-workspace deletion via parent `FILE_DELETE_CHILD` by applying
//!   a three-in-one security descriptor edit in a single `SetNamedSecurityInfoW`
//!   call: capability SID allow ACE (`OI|CI`), `Everyone` `FILE_DELETE_CHILD`
//!   deny ACE (`CI` only — never `OI` so `GENERIC_ALL` file opens keep working),
//!   and Low Mandatory Integrity Label (`NO_WRITE_UP`, `OI|CI`).
//! - Never modifies ACLs on user sensitive directories (`~/.ssh`, `~/.aws`,
//!   `%USERPROFILE%`, shared `%TEMP%`, or drive roots).
//! - Does NOT provide kernel-level read denial or kernel-level network
//!   blocking (built-in file tools retain full read-deny protection; explicit
//!   `network_mode = "block"` fails closed on this backend).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use mxc_sdk::mxc_common::cmdline::{CommandLineContext, cmdline_from_argv_for_context};
use sha2::{Digest as _, Sha256};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
    HANDLE_FLAG_INHERIT, HLOCAL, INVALID_HANDLE_VALUE, LocalFree, PSID, SetHandleInformation,
    WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSidToSidW, DENY_ACCESS, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW,
    NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS, SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW,
    TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows::Win32::Security::{
    ACE_FLAGS, ACL, ACL_REVISION, AddMandatoryAce, CONTAINER_INHERIT_ACE, CopySid,
    CreateRestrictedToken, CreateWellKnownSid, DACL_SECURITY_INFORMATION, DISABLE_MAX_PRIVILEGE,
    EqualSid, GetLengthSid, GetTokenInformation, InitializeAcl, IsValidSid,
    LABEL_SECURITY_INFORMATION, OBJECT_INHERIT_ACE, SID_AND_ATTRIBUTES,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
    TOKEN_ASSIGN_PRIMARY, TOKEN_DEFAULT_DACL, TOKEN_DUPLICATE, TOKEN_GROUPS, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenDefaultDacl, TokenGroups, TokenIntegrityLevel, WRITE_RESTRICTED,
    WinLowLabelSid, WinWorldSid,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ALL_ACCESS, FILE_DELETE_CHILD, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_WRITE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, LOCKFILE_EXCLUSIVE_LOCK, LockFileEx, OPEN_ALWAYS,
    UnlockFileEx,
};
use windows::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::IO::OVERLAPPED;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Memory::{LPTR, LocalAlloc};
use windows::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, GetCurrentProcess,
    GetExitCodeProcess, INFINITE, OpenProcessToken, PROCESS_INFORMATION, ResumeThread,
    STARTF_USESHOWWINDOW, STARTF_USESTDHANDLES, STARTUPINFOW, TerminateProcess,
    WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use super::policy::LaunchPlan;

const SE_GROUP_LOGON_ID: u32 = 0xC000_0000;
const SE_GROUP_INTEGRITY: u32 = 0x0000_0020;
const DELETE_ACCESS: u32 = 0x0001_0000;
const STANDARD_RIGHTS_WRITE: u32 = 0x0002_0000;
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_DENIED_ACE_TYPE: u8 = 1;
const SYSTEM_MANDATORY_LABEL_ACE_TYPE: u8 = 0x11;
const SYSTEM_MANDATORY_LABEL_NO_WRITE_UP: u32 = 0x0000_0001;
const SECURITY_MAX_SID_SIZE: usize = 68;
const ACL_HEADER_SIZE: usize = 8;
const MANDATORY_ACE_OVERHEAD: usize = 8;

/// Capability-SID write + delete mask (excludes `WRITE_DAC`, `WRITE_OWNER`,
/// and `READ_CONTROL` so confined children cannot alter ACLs or ownership).
const GRANT_MASK: u32 = (FILE_GENERIC_WRITE.0 | DELETE_ACCESS | FILE_DELETE_CHILD.0)
    & !STANDARD_RIGHTS_WRITE;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// Derive a deterministic `S-1-4-<u30>-<u30>` capability SID string for a
/// workspace root (matching `deepseek-harness` `sandbox-windows-acl`).
pub(crate) fn workspace_write_sid(canonical_root: &Path) -> String {
    let (first, second) = hash_path_subauthorities(canonical_root);
    format!("S-1-4-{first}-{second}")
}

/// Derive a distinct `S-1-4-<u30>-<u30>-1` capability SID string for an
/// ephemeral private temp directory.
pub(crate) fn temp_write_sid(canonical_temp: &Path) -> String {
    let (first, second) = hash_path_subauthorities(canonical_temp);
    format!("S-1-4-{first}-{second}-1")
}

fn hash_path_subauthorities(path: &Path) -> (u32, u32) {
    let normalized = canonical_display(path).to_string_lossy().to_lowercase();
    let digest = Sha256::digest(normalized.as_bytes());
    let first = u32::from_le_bytes([digest[0], digest[1], digest[2], digest[3]]) & 0x3FFF_FFFF;
    let second = u32::from_le_bytes([digest[4], digest[5], digest[6], digest[7]]) & 0x3FFF_FFFF;
    // Keep non-zero sub-authorities so the SID is always distinct from reserved 0 values.
    (first.max(1), second.max(1))
}

fn canonical_display(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn same_path_ci(a: &Path, b: &Path) -> bool {
    canonical_display(a)
        .to_string_lossy()
        .eq_ignore_ascii_case(&canonical_display(b).to_string_lossy())
}

fn path_within_ci(child: &Path, parent: &Path) -> bool {
    let child_s = canonical_display(child)
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_lowercase();
    let parent_s = canonical_display(parent)
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_lowercase();
    child_s == parent_s
        || child_s
            .strip_prefix(&parent_s)
            .is_some_and(|rest| rest.starts_with('\\'))
}

fn is_volume_root(path: &Path) -> bool {
    let canonical = canonical_display(path);
    canonical.parent().is_none()
}

/// Owned Windows HANDLE closed automatically on drop.
struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && self.0.0 != 0 {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Owned SID bytes allocated in Rust memory (aligned for Win32 `PSID`).
struct OwnedSid(Vec<u64>);

impl OwnedSid {
    fn from_bytes(bytes: &[u8]) -> Self {
        let words = bytes.len().div_ceil(8).max(1);
        let mut buf = vec![0u64; words];
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf.as_mut_ptr() as *mut u8, bytes.len());
        }
        Self(buf)
    }

    fn psid(&self) -> PSID {
        PSID(self.0.as_ptr() as *mut c_void)
    }

    fn from_well_known(kind: windows::Win32::Security::WELL_KNOWN_SID_TYPE) -> Result<Self, String> {
        let mut raw = vec![0u8; SECURITY_MAX_SID_SIZE];
        let mut size = SECURITY_MAX_SID_SIZE as u32;
        unsafe {
            CreateWellKnownSid(kind, None, PSID(raw.as_mut_ptr() as *mut c_void), &mut size)
                .map_err(|e| format!("CreateWellKnownSid({kind:?}) failed: {e}"))?;
        }
        raw.truncate(size as usize);
        let sid = Self::from_bytes(&raw);
        if unsafe { !IsValidSid(sid.psid()).as_bool() } {
            return Err(format!("CreateWellKnownSid({kind:?}) produced invalid SID"));
        }
        Ok(sid)
    }

    fn from_string(s: &str) -> Result<Self, String> {
        let wide = to_wide_nul(s);
        let mut local_sid = PSID::default();
        unsafe {
            ConvertStringSidToSidW(PCWSTR(wide.as_ptr()), &mut local_sid)
                .map_err(|e| format!("ConvertStringSidToSidW({s}) failed: {e}"))?;
        }
        let len = unsafe { GetLengthSid(local_sid) } as usize;
        if len == 0 || len > SECURITY_MAX_SID_SIZE {
            unsafe {
                let _ = LocalFree(HLOCAL(local_sid.0));
            }
            return Err(format!("ConvertStringSidToSidW({s}) returned invalid length {len}"));
        }
        let mut bytes = vec![0u8; len];
        let copy_res = unsafe { CopySid(len as u32, PSID(bytes.as_mut_ptr() as *mut c_void), local_sid) };
        unsafe {
            let _ = LocalFree(HLOCAL(local_sid.0));
        }
        copy_res.map_err(|e| format!("CopySid({s}) failed: {e}"))?;
        let sid = Self::from_bytes(&bytes);
        if unsafe { !IsValidSid(sid.psid()).as_bool() } {
            return Err(format!("SID {s} failed IsValidSid"));
        }
        Ok(sid)
    }
}

fn open_current_process_token() -> Result<OwnedHandle, String> {
    let mut token = HANDLE::default();
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY,
            &mut token,
        )
        .map_err(|e| format!("OpenProcessToken failed: {e}"))?;
    }
    Ok(OwnedHandle(token))
}

fn find_logon_sid(token: HANDLE) -> Result<OwnedSid, String> {
    let mut needed: u32 = 0;
    let _ = unsafe { GetTokenInformation(token, TokenGroups, None, 0, &mut needed) };
    if needed == 0 {
        return Err(format!(
            "GetTokenInformation(TokenGroups) size query failed: {:?}",
            unsafe { GetLastError() }
        ));
    }
    let mut buf = vec![0u8; needed as usize];
    unsafe {
        GetTokenInformation(
            token,
            TokenGroups,
            Some(buf.as_mut_ptr() as *mut c_void),
            needed,
            &mut needed,
        )
        .map_err(|e| format!("GetTokenInformation(TokenGroups) failed: {e}"))?;
    }
    let groups = unsafe { &*(buf.as_ptr() as *const TOKEN_GROUPS) };
    let count = groups.GroupCount as usize;
    let slice = unsafe { std::slice::from_raw_parts(groups.Groups.as_ptr(), count) };
    for entry in slice {
        if (entry.Attributes & SE_GROUP_LOGON_ID) == SE_GROUP_LOGON_ID && !entry.Sid.0.is_null() {
            let len = unsafe { GetLengthSid(entry.Sid) } as usize;
            if len == 0 || len > SECURITY_MAX_SID_SIZE {
                continue;
            }
            let mut bytes = vec![0u8; len];
            unsafe {
                CopySid(len as u32, PSID(bytes.as_mut_ptr() as *mut c_void), entry.Sid)
                    .map_err(|e| format!("CopySid(logon SID) failed: {e}"))?;
            }
            return Ok(OwnedSid::from_bytes(&bytes));
        }
    }
    Err(format!(
        "no logon SID (SE_GROUP_LOGON_ID) found among {count} token groups"
    ))
}

/// Read-only availability probe for the Windows degraded Restricted Token backend.
///
/// Never modifies any filesystem ACL or token state.
pub(crate) fn is_available() -> bool {
    let Ok(token) = open_current_process_token() else {
        return false;
    };
    find_logon_sid(token.raw()).is_ok()
        && OwnedSid::from_well_known(WinWorldSid).is_ok()
        && OwnedSid::from_well_known(WinLowLabelSid).is_ok()
}

/// Serialize read-merge-write ACL operations per canonical directory path using
/// an exclusive `LockFileEx` byte lock under `<host_temp>\pig-acl-locks\`.
fn with_path_lock<T>(path: &Path, action: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let canonical = canonical_display(path).to_string_lossy().to_lowercase();
    let digest = Sha256::digest(canonical.as_bytes());
    let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    let lock_dir = std::env::temp_dir().join("pig-acl-locks");
    std::fs::create_dir_all(&lock_dir)
        .map_err(|e| format!("create ACL lock directory {} failed: {e}", lock_dir.display()))?;
    let lock_path = lock_dir.join(format!("{hex}.lock"));
    let wide = to_wide_nul(&lock_path.to_string_lossy());
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_ALWAYS,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            HANDLE::default(),
        )
        .map_err(|e| format!("CreateFileW(lock {}) failed: {e}", lock_path.display()))?
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(format!("CreateFileW(lock {}) returned INVALID_HANDLE_VALUE", lock_path.display()));
    }
    let owned = OwnedHandle(handle);
    let mut overlapped = OVERLAPPED::default();
    unsafe {
        LockFileEx(owned.raw(), LOCKFILE_EXCLUSIVE_LOCK, 0, 1, 0, &mut overlapped)
            .map_err(|e| format!("LockFileEx({}) failed: {e}", lock_path.display()))?;
    }
    let result = action();
    let _ = unsafe { UnlockFileEx(owned.raw(), 0, 1, 0, &mut overlapped) };
    result
}

fn build_explicit_access(
    sid: PSID,
    mode: windows::Win32::Security::Authorization::ACCESS_MODE,
    permissions: u32,
    inheritance: ACE_FLAGS,
) -> EXPLICIT_ACCESS_W {
    EXPLICIT_ACCESS_W {
        grfAccessPermissions: permissions,
        grfAccessMode: mode,
        grfInheritance: inheritance,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: PWSTR(sid.0 as *mut u16),
        },
    }
}

/// Inspect an ACL for an exact `(ace_type, ace_flags, mask, inline_sid)` match.
///
/// The ACE's SID sits inline starting at byte offset 8 (`ACE_HEADER` is 4 bytes,
/// `ACCESS_MASK` is 4 bytes).
unsafe fn acl_has_exact_entry(
    acl: *const ACL,
    ace_type: u8,
    ace_flags: u8,
    mask: u32,
    expected_sid: PSID,
) -> bool {
    if acl.is_null() {
        return false;
    }
    let header = unsafe { *acl };
    let acl_size = usize::from(header.AclSize);
    let ace_count = usize::from(header.AceCount);
    if !(ACL_HEADER_SIZE..=1_048_576).contains(&acl_size) {
        return false;
    }
    let base = acl as *const u8;
    let mut offset = ACL_HEADER_SIZE;
    for _ in 0..ace_count {
        if offset + 8 > acl_size {
            return false;
        }
        let cur_type = unsafe { *base.add(offset) };
        let cur_flags = unsafe { *base.add(offset + 1) };
        let ace_size =
            u16::from_le_bytes(unsafe { [*base.add(offset + 2), *base.add(offset + 3)] }) as usize;
        if ace_size < 8 || offset + ace_size > acl_size {
            return false;
        }
        let cur_mask = u32::from_le_bytes(unsafe {
            [
                *base.add(offset + 4),
                *base.add(offset + 5),
                *base.add(offset + 6),
                *base.add(offset + 7),
            ]
        });
        if cur_type == ace_type && cur_flags == ace_flags && cur_mask == mask {
            let inline_sid = PSID(unsafe { base.add(offset + 8) as *mut c_void });
            if unsafe { IsValidSid(inline_sid).as_bool() && EqualSid(inline_sid, expected_sid).is_ok() }
            {
                return true;
            }
        }
        offset += ace_size;
    }
    false
}

unsafe fn acl_has_foreign_capability_grant(acl: *const ACL, excluding_sid: PSID) -> bool {
    if acl.is_null() {
        return false;
    }
    let header = unsafe { *acl };
    let acl_size = usize::from(header.AclSize);
    let ace_count = usize::from(header.AceCount);
    if !(ACL_HEADER_SIZE..=1_048_576).contains(&acl_size) {
        return false;
    }
    let base = acl as *const u8;
    let mut offset = ACL_HEADER_SIZE;
    for _ in 0..ace_count {
        if offset + 8 > acl_size {
            return false;
        }
        let cur_type = unsafe { *base.add(offset) };
        let ace_size =
            u16::from_le_bytes(unsafe { [*base.add(offset + 2), *base.add(offset + 3)] }) as usize;
        if ace_size < 8 || offset + ace_size > acl_size {
            return false;
        }
        let cur_mask = u32::from_le_bytes(unsafe {
            [
                *base.add(offset + 4),
                *base.add(offset + 5),
                *base.add(offset + 6),
                *base.add(offset + 7),
            ]
        });
        if cur_type == ACCESS_ALLOWED_ACE_TYPE && cur_mask == GRANT_MASK {
            let inline_sid = PSID(unsafe { base.add(offset + 8) as *mut c_void });
            if unsafe { IsValidSid(inline_sid).as_bool() && EqualSid(inline_sid, excluding_sid).is_err() }
            {
                return true;
            }
        }
        offset += ace_size;
    }
    false
}

fn build_low_label_acl(low_label_sid: PSID) -> Result<*mut ACL, String> {
    let sid_len = unsafe { GetLengthSid(low_label_sid) } as usize;
    if sid_len == 0 {
        return Err("GetLengthSid(Low label SID) returned 0".to_string());
    }
    let acl_len = ACL_HEADER_SIZE + MANDATORY_ACE_OVERHEAD + sid_len;
    let mem = unsafe { LocalAlloc(LPTR, acl_len) }
        .map_err(|e| format!("LocalAlloc(Low label ACL) failed: {e}"))?;
    let acl = mem.0 as *mut ACL;
    if let Err(e) = unsafe { InitializeAcl(acl, acl_len as u32, ACL_REVISION) } {
        unsafe {
            let _ = LocalFree(mem);
        }
        return Err(format!("InitializeAcl(Low label ACL) failed: {e}"));
    }
    if let Err(e) = unsafe {
        AddMandatoryAce(
            acl,
            ACL_REVISION,
            SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            SYSTEM_MANDATORY_LABEL_NO_WRITE_UP,
            low_label_sid,
        )
    } {
        unsafe {
            let _ = LocalFree(mem);
        }
        return Err(format!("AddMandatoryAce(Low label ACL) failed: {e}"));
    }
    Ok(acl)
}

/// Apply the three-in-one write confinement grant to `path`:
/// 1. `GRANT_MASK` (`OI|CI`) Allow ACE for `capability_sid`.
/// 2. `FILE_DELETE_CHILD` (`CI` ONLY — never `OI`) Deny ACE for `Everyone`.
/// 3. Low Mandatory Integrity Label (`NO_WRITE_UP`, `OI|CI`).
///
/// Skips `SetNamedSecurityInfoW` completely when all three exact entries are
/// already present (standing workspace reuse).
fn grant_write(
    path: &Path,
    capability_sid: PSID,
    world_sid: PSID,
    low_label_sid: PSID,
) -> Result<(), String> {
    with_path_lock(path, || {
        let wide = to_wide_nul(&path.to_string_lossy());
        let mut old_dacl: *mut ACL = std::ptr::null_mut();
        let mut old_sacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = windows::Win32::Security::PSECURITY_DESCRIPTOR::default();
        let read_err = unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut old_dacl),
                Some(&mut old_sacl),
                &mut descriptor,
            )
        };
        if read_err != ERROR_SUCCESS {
            return Err(format!(
                "GetNamedSecurityInfoW({}) failed with Win32 error {}",
                path.display(),
                read_err.0
            ));
        }

        let oi_ci = (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE).0 as u8;
        let ci_only = CONTAINER_INHERIT_ACE.0 as u8;
        let already_granted = unsafe {
            acl_has_exact_entry(
                old_dacl,
                ACCESS_ALLOWED_ACE_TYPE,
                oi_ci,
                GRANT_MASK,
                capability_sid,
            ) && acl_has_exact_entry(
                old_dacl,
                ACCESS_DENIED_ACE_TYPE,
                ci_only,
                FILE_DELETE_CHILD.0,
                world_sid,
            ) && acl_has_exact_entry(
                old_sacl,
                SYSTEM_MANDATORY_LABEL_ACE_TYPE,
                oi_ci,
                SYSTEM_MANDATORY_LABEL_NO_WRITE_UP,
                low_label_sid,
            )
        };
        if already_granted {
            if !descriptor.0.is_null() {
                unsafe {
                    let _ = LocalFree(HLOCAL(descriptor.0));
                }
            }
            return Ok(());
        }

        let label_acl = match build_low_label_acl(low_label_sid) {
            Ok(acl) => acl,
            Err(err) => {
                if !descriptor.0.is_null() {
                    unsafe {
                        let _ = LocalFree(HLOCAL(descriptor.0));
                    }
                }
                return Err(err);
            }
        };

        let entries = [
            build_explicit_access(
                capability_sid,
                GRANT_ACCESS,
                GRANT_MASK,
                SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            ),
            build_explicit_access(
                world_sid,
                DENY_ACCESS,
                FILE_DELETE_CHILD.0,
                CONTAINER_INHERIT_ACE,
            ),
        ];
        let mut new_dacl: *mut ACL = std::ptr::null_mut();
        let merge_err = unsafe {
            SetEntriesInAclW(
                Some(&entries),
                (!old_dacl.is_null()).then_some(old_dacl as *const ACL),
                &mut new_dacl,
            )
        };
        if !descriptor.0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(descriptor.0));
            }
        }
        if merge_err != ERROR_SUCCESS || new_dacl.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(label_acl as *mut c_void));
            }
            return Err(format!(
                "SetEntriesInAclW(grant {}) failed with Win32 error {}",
                path.display(),
                merge_err.0
            ));
        }

        let apply_err = unsafe {
            SetNamedSecurityInfoW(
                PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION,
                PSID::default(),
                PSID::default(),
                Some(new_dacl as *const ACL),
                Some(label_acl as *const ACL),
            )
        };
        unsafe {
            let _ = LocalFree(HLOCAL(new_dacl as *mut c_void));
            let _ = LocalFree(HLOCAL(label_acl as *mut c_void));
        }
        if apply_err != ERROR_SUCCESS {
            return Err(format!(
                "SetNamedSecurityInfoW(grant {}) failed with Win32 error {} \
                 (the workspace root must be owned by the current user with WRITE_DAC and WRITE_OWNER)",
                path.display(),
                apply_err.0
            ));
        }
        Ok(())
    })
}

/// Protect a workspace metadata subdirectory (`.pigcode`, `.agents`, `.git/hooks`, …)
/// against modification by `capability_sid` without affecting the user's own access.
fn deny_metadata_write(path: &Path, capability_sid: PSID) -> Result<(), String> {
    if !path.is_dir() {
        return Ok(());
    }
    with_path_lock(path, || {
        let wide = to_wide_nul(&path.to_string_lossy());
        let mut old_dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = windows::Win32::Security::PSECURITY_DESCRIPTOR::default();
        let read_err = unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut old_dacl),
                None,
                &mut descriptor,
            )
        };
        if read_err != ERROR_SUCCESS {
            return Err(format!(
                "GetNamedSecurityInfoW(carve-out {}) failed with Win32 error {}",
                path.display(),
                read_err.0
            ));
        }
        let oi_ci = (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE).0 as u8;
        let already_denied = unsafe {
            acl_has_exact_entry(
                old_dacl,
                ACCESS_DENIED_ACE_TYPE,
                oi_ci,
                GRANT_MASK,
                capability_sid,
            )
        };
        if already_denied {
            if !descriptor.0.is_null() {
                unsafe {
                    let _ = LocalFree(HLOCAL(descriptor.0));
                }
            }
            return Ok(());
        }

        let entries = [build_explicit_access(
            capability_sid,
            DENY_ACCESS,
            GRANT_MASK,
            SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        )];
        let mut new_dacl: *mut ACL = std::ptr::null_mut();
        let merge_err = unsafe {
            SetEntriesInAclW(
                Some(&entries),
                (!old_dacl.is_null()).then_some(old_dacl as *const ACL),
                &mut new_dacl,
            )
        };
        if !descriptor.0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(descriptor.0));
            }
        }
        if merge_err != ERROR_SUCCESS || new_dacl.is_null() {
            return Err(format!(
                "SetEntriesInAclW(carve-out {}) failed with Win32 error {}",
                path.display(),
                merge_err.0
            ));
        }
        let apply_err = unsafe {
            SetNamedSecurityInfoW(
                PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                PSID::default(),
                PSID::default(),
                Some(new_dacl as *const ACL),
                None,
            )
        };
        unsafe {
            let _ = LocalFree(HLOCAL(new_dacl as *mut c_void));
        }
        if apply_err != ERROR_SUCCESS {
            return Err(format!(
                "SetNamedSecurityInfoW(carve-out {}) failed with Win32 error {}",
                path.display(),
                apply_err.0
            ));
        }
        Ok(())
    })
}

/// Revoke an ephemeral capability grant (used for per-launch private temp dirs).
fn revoke_write(path: &Path, capability_sid: PSID) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    with_path_lock(path, || {
        let wide = to_wide_nul(&path.to_string_lossy());
        let mut old_dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = windows::Win32::Security::PSECURITY_DESCRIPTOR::default();
        let read_err = unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut old_dacl),
                None,
                &mut descriptor,
            )
        };
        if read_err != ERROR_SUCCESS {
            return Err(format!(
                "GetNamedSecurityInfoW(revoke {}) failed with Win32 error {}",
                path.display(),
                read_err.0
            ));
        }
        let keep_label = unsafe { acl_has_foreign_capability_grant(old_dacl, capability_sid) };
        let entries = [build_explicit_access(
            capability_sid,
            REVOKE_ACCESS,
            0,
            SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        )];
        let mut new_dacl: *mut ACL = std::ptr::null_mut();
        let merge_err = unsafe {
            SetEntriesInAclW(
                Some(&entries),
                (!old_dacl.is_null()).then_some(old_dacl as *const ACL),
                &mut new_dacl,
            )
        };
        if !descriptor.0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(descriptor.0));
            }
        }
        if merge_err != ERROR_SUCCESS || new_dacl.is_null() {
            return Err(format!(
                "SetEntriesInAclW(revoke {}) failed with Win32 error {}",
                path.display(),
                merge_err.0
            ));
        }
        let info_flags = if keep_label {
            DACL_SECURITY_INFORMATION
        } else {
            DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION
        };
        let apply_err = unsafe {
            SetNamedSecurityInfoW(
                PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                info_flags,
                PSID::default(),
                PSID::default(),
                Some(new_dacl as *const ACL),
                None,
            )
        };
        unsafe {
            let _ = LocalFree(HLOCAL(new_dacl as *mut c_void));
        }
        if apply_err != ERROR_SUCCESS {
            return Err(format!(
                "SetNamedSecurityInfoW(revoke {}) failed with Win32 error {}",
                path.display(),
                apply_err.0
            ));
        }
        Ok(())
    })
}

/// RAII cleanup guard for the per-launch private temp directory.
struct PrivateTempGuard {
    dir: PathBuf,
    sid: OwnedSid,
}

impl Drop for PrivateTempGuard {
    fn drop(&mut self) {
        let _ = revoke_write(&self.dir, self.sid.psid());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn set_token_integrity_low(token: HANDLE, low_label_sid: PSID) -> Result<(), String> {
    let sid_len = unsafe { GetLengthSid(low_label_sid) } as usize;
    if sid_len == 0 {
        return Err("GetLengthSid(Low label SID) returned 0".to_string());
    }
    let header_len = std::mem::size_of::<TOKEN_MANDATORY_LABEL>();
    let total_len = header_len + sid_len;
    let words = total_len.div_ceil(8);
    let mut buf = vec![0u64; words];
    let label = TOKEN_MANDATORY_LABEL {
        Label: SID_AND_ATTRIBUTES {
            Sid: low_label_sid,
            Attributes: SE_GROUP_INTEGRITY,
        },
    };
    unsafe {
        std::ptr::write(buf.as_mut_ptr() as *mut TOKEN_MANDATORY_LABEL, label);
        SetTokenInformation(
            token,
            TokenIntegrityLevel,
            buf.as_ptr() as *const c_void,
            total_len as u32,
        )
        .map_err(|e| format!("SetTokenInformation(TokenIntegrityLevel=Low) failed: {e}"))?;
    }
    Ok(())
}

/// Extend the restricted token's Default DACL with `FILE_ALL_ACCESS` for a
/// restricting SID (`temp_sid` / `workspace_sid` / `Everyone`) so grandchild
/// anonymous pipes (child stdio) pass the write-restricted pass-2 check.
fn extend_token_default_dacl(token: HANDLE, grant_sid: PSID) -> Result<(), String> {
    let mut needed: u32 = 0;
    let _ = unsafe { GetTokenInformation(token, TokenDefaultDacl, None, 0, &mut needed) };
    if needed == 0 {
        return Err(format!(
            "GetTokenInformation(TokenDefaultDacl) size query failed: {:?}",
            unsafe { GetLastError() }
        ));
    }
    let mut buf = vec![0u8; needed as usize];
    unsafe {
        GetTokenInformation(
            token,
            TokenDefaultDacl,
            Some(buf.as_mut_ptr() as *mut c_void),
            needed,
            &mut needed,
        )
        .map_err(|e| format!("GetTokenInformation(TokenDefaultDacl) failed: {e}"))?;
    }
    let current = unsafe { *(buf.as_ptr() as *const TOKEN_DEFAULT_DACL) };
    let entries = [build_explicit_access(
        grant_sid,
        GRANT_ACCESS,
        FILE_ALL_ACCESS.0,
        ACE_FLAGS(0),
    )];
    let mut new_dacl: *mut ACL = std::ptr::null_mut();
    let merge_err = unsafe {
        SetEntriesInAclW(
            Some(&entries),
            (!current.DefaultDacl.is_null()).then_some(current.DefaultDacl as *const ACL),
            &mut new_dacl,
        )
    };
    if merge_err != ERROR_SUCCESS || new_dacl.is_null() {
        return Err(format!(
            "SetEntriesInAclW(TokenDefaultDacl) failed with Win32 error {}",
            merge_err.0
        ));
    }
    let updated = TOKEN_DEFAULT_DACL {
        DefaultDacl: new_dacl,
    };
    let set_res = unsafe {
        SetTokenInformation(
            token,
            TokenDefaultDacl,
            &updated as *const TOKEN_DEFAULT_DACL as *const c_void,
            std::mem::size_of::<TOKEN_DEFAULT_DACL>() as u32,
        )
    };
    unsafe {
        let _ = LocalFree(HLOCAL(new_dacl as *mut c_void));
    }
    set_res.map_err(|e| format!("SetTokenInformation(TokenDefaultDacl) failed: {e}"))
}

fn create_restricted_token(
    process_token: HANDLE,
    restricting_sids: &[PSID],
    default_dacl_sid: PSID,
    low_label_sid: PSID,
) -> Result<OwnedHandle, String> {
    let entries: Vec<SID_AND_ATTRIBUTES> = restricting_sids
        .iter()
        .map(|&sid| SID_AND_ATTRIBUTES {
            Sid: sid,
            Attributes: 0,
        })
        .collect();
    let mut restricted = HANDLE::default();
    unsafe {
        CreateRestrictedToken(
            process_token,
            DISABLE_MAX_PRIVILEGE | WRITE_RESTRICTED,
            None,
            None,
            Some(&entries),
            &mut restricted,
        )
        .map_err(|e| format!("CreateRestrictedToken failed: {e}"))?;
    }
    let owned = OwnedHandle(restricted);
    set_token_integrity_low(owned.raw(), low_label_sid)?;
    extend_token_default_dacl(owned.raw(), default_dacl_sid)?;
    Ok(owned)
}

fn create_kill_on_close_job() -> Result<OwnedHandle, String> {
    let job = unsafe { CreateJobObjectW(None, None) }
        .map_err(|e| format!("CreateJobObjectW failed: {e}"))?;
    let owned = OwnedHandle(job);
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        SetInformationJobObject(
            owned.raw(),
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
        .map_err(|e| format!("SetInformationJobObject(KILL_ON_JOB_CLOSE) failed: {e}"))?;
    }
    Ok(owned)
}

fn build_unicode_env_block(env: &BTreeMap<String, String>) -> Vec<u16> {
    // Windows requires case-insensitive sorted environment blocks for Unicode creation.
    let mut pairs: Vec<(&String, &String)> = env.iter().collect();
    pairs.sort_by(|(a, _), (b, _)| a.to_uppercase().cmp(&b.to_uppercase()));
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in pairs {
        if key.is_empty() || key.contains('=') || key.contains('\0') || value.contains('\0') {
            continue;
        }
        block.extend(key.encode_utf16());
        block.push(b'=' as u16);
        block.extend(value.encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

fn spawn_and_wait(
    token: HANDLE,
    plan: &LaunchPlan,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let mut argv = Vec::with_capacity(plan.args.len() + 1);
    argv.push(plan.program.clone());
    argv.extend(plan.args.iter().cloned());
    let command_line = cmdline_from_argv_for_context(&argv, CommandLineContext::WindowsCreateProcess)
        .map_err(|e| format!("cannot build Windows command line: {e}"))?;
    let mut cmd_wide = to_wide_nul(&command_line);
    let cwd_wide = to_wide_nul(&plan.working_directory.to_string_lossy());
    let env_block = build_unicode_env_block(env);

    let job = create_kill_on_close_job()?;

    // Point lpDesktop explicitly at Winsta0\Default so user32.dll inside
    // restricted-token children (e.g., powershell.exe) does not fail with
    // STATUS_DLL_INIT_FAILED (0xC0000142) when the parent runs on a custom
    // desktop whose DACL excludes the restricted token. Low Integrity UIPI
    // already isolates the child from Medium/High-IL desktop windows.
    let mut desktop_wide = to_wide_nul(r"Winsta0\Default");
    let stdin_h = unsafe { GetStdHandle(STD_INPUT_HANDLE) }.unwrap_or_default();
    let stdout_h = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.unwrap_or_default();
    let stderr_h = unsafe { GetStdHandle(STD_ERROR_HANDLE) }.unwrap_or_default();
    for handle in [stdin_h, stdout_h, stderr_h] {
        if !handle.is_invalid() && handle.0 != 0 {
            let _ = unsafe {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)
            };
        }
    }

    let mut startup = STARTUPINFOW::default();
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    startup.lpDesktop = PWSTR(desktop_wide.as_mut_ptr());
    startup.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW;
    startup.wShowWindow = 0; // SW_HIDE
    startup.hStdInput = stdin_h;
    startup.hStdOutput = stdout_h;
    startup.hStdError = stderr_h;

    let mut proc_info = PROCESS_INFORMATION::default();
    // Deliberately omit CREATE_NO_WINDOW and CREATE_NEW_CONSOLE: under a
    // restricted token they cause STATUS_DLL_INIT_FAILED (0xC0000142).
    let creation_flags = CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT;
    unsafe {
        CreateProcessAsUserW(
            token,
            None,
            PWSTR(cmd_wide.as_mut_ptr()),
            None,
            None,
            true,
            creation_flags,
            Some(env_block.as_ptr() as *const c_void),
            PCWSTR(cwd_wide.as_ptr()),
            &startup,
            &mut proc_info,
        )
        .map_err(|e| format!("CreateProcessAsUserW({}) failed: {e}", plan.program))?;
    }
    let child_proc = OwnedHandle(proc_info.hProcess);
    let child_thread = OwnedHandle(proc_info.hThread);

    if let Err(e) = unsafe { AssignProcessToJobObject(job.raw(), child_proc.raw()) } {
        unsafe {
            let _ = TerminateProcess(child_proc.raw(), 1);
        }
        return Err(format!("AssignProcessToJobObject failed: {e}"));
    }

    let prev_suspend = unsafe { ResumeThread(child_thread.raw()) };
    if prev_suspend == u32::MAX {
        unsafe {
            let _ = TerminateProcess(child_proc.raw(), 1);
        }
        return Err(format!("ResumeThread failed: {:?}", unsafe { GetLastError() }));
    }

    let wait = unsafe { WaitForSingleObject(child_proc.raw(), INFINITE) };
    if wait != WAIT_OBJECT_0 {
        return Err(format!("WaitForSingleObject failed with status {wait:?}"));
    }
    let mut exit_code: u32 = 1;
    unsafe {
        GetExitCodeProcess(child_proc.raw(), &mut exit_code)
            .map_err(|e| format!("GetExitCodeProcess failed: {e}"))?;
    }
    // Dropping `job` terminates any remaining descendant processes immediately.
    drop(job);
    Ok(exit_code as i32)
}

/// Launch `plan` under the degraded Windows Restricted Token + Low Integrity
/// sandbox and return the child's exit code.
pub(crate) fn launch(plan: &LaunchPlan, env: &BTreeMap<String, String>) -> Result<i32, String> {
    if !plan.network_allow && plan.network_proxy_port.is_none() {
        return Err(
            "Windows restricted-token degraded sandbox cannot enforce network blocking; \
             set `[sandbox] network_mode = \"allow\"` or run on a Windows build supporting PSEC"
                .to_string(),
        );
    }

    let process_token = open_current_process_token()?;
    let logon_sid = find_logon_sid(process_token.raw())?;
    let world_sid = OwnedSid::from_well_known(WinWorldSid)?;
    let low_label_sid = OwnedSid::from_well_known(WinLowLabelSid)?;

    let host_temp = canonical_display(&std::env::temp_dir());
    let mut authorized_roots: Vec<PathBuf> = Vec::new();
    for root in &plan.readwrite_paths {
        let canonical = canonical_display(root);
        // Never stamp ACLs on the shared host `%TEMP%` directory: a private
        // ephemeral temp directory is created below instead.
        if same_path_ci(&canonical, &host_temp) {
            continue;
        }
        if is_volume_root(&canonical) {
            return Err(format!(
                "refusing to apply Windows restricted-token ACL grant to volume root {}",
                canonical.display()
            ));
        }
        if !canonical.is_dir() {
            continue;
        }
        if !authorized_roots.iter().any(|existing| same_path_ci(existing, &canonical)) {
            authorized_roots.push(canonical);
        }
    }

    let mut workspace_sids: Vec<OwnedSid> = Vec::with_capacity(authorized_roots.len());
    for root in &authorized_roots {
        let sid_str = workspace_write_sid(root);
        let sid = OwnedSid::from_string(&sid_str)?;
        grant_write(root, sid.psid(), world_sid.psid(), low_label_sid.psid())?;
        // Protect workspace metadata carve-outs (`.pigcode`, `.agents`, `.git/hooks`, …)
        // against modification by this workspace capability SID.
        for carve_out in &plan.metadata_readonly_paths {
            if path_within_ci(carve_out, root) && !same_path_ci(carve_out, root) {
                deny_metadata_write(carve_out, sid.psid())?;
            }
        }
        workspace_sids.push(sid);
    }

    let mut effective_env = env.clone();
    let _temp_guard = if !authorized_roots.is_empty() {
        let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let private_temp = host_temp.join(format!(
            "pig-sandbox-tmp-{}-{seq}-{nanos:x}",
            std::process::id(),
        ));
        if authorized_roots
            .iter()
            .any(|root| path_within_ci(&private_temp, root) || path_within_ci(root, &private_temp))
        {
            return Err(format!(
                "private sandbox temp directory {} overlaps a writable root",
                private_temp.display()
            ));
        }
        std::fs::create_dir_all(&private_temp)
            .map_err(|e| format!("create private sandbox temp dir failed: {e}"))?;
        let temp_sid_str = temp_write_sid(&private_temp);
        let temp_sid = OwnedSid::from_string(&temp_sid_str)?;
        if let Err(err) = grant_write(
            &private_temp,
            temp_sid.psid(),
            world_sid.psid(),
            low_label_sid.psid(),
        ) {
            let _ = std::fs::remove_dir_all(&private_temp);
            return Err(err);
        }
        let temp_str = private_temp.to_string_lossy().into_owned();
        effective_env.retain(|key, _| {
            !key.eq_ignore_ascii_case("TEMP") && !key.eq_ignore_ascii_case("TMP")
        });
        effective_env.insert("TEMP".to_string(), temp_str.clone());
        effective_env.insert("TMP".to_string(), temp_str);
        Some(PrivateTempGuard {
            dir: private_temp,
            sid: temp_sid,
        })
    } else {
        None
    };

    // Restricting SIDs: Logon SID + Everyone (keep-alive for DLL/CNG init; NO
    // Authenticated Users / INTERACTIVE / LOCAL) plus authorized write SIDs.
    let mut restricting_sids: Vec<PSID> = vec![logon_sid.psid(), world_sid.psid()];
    for sid in &workspace_sids {
        restricting_sids.push(sid.psid());
    }
    if let Some(guard) = &_temp_guard {
        restricting_sids.push(guard.sid.psid());
    }
    let default_dacl_sid = _temp_guard
        .as_ref()
        .map(|g| g.sid.psid())
        .or_else(|| workspace_sids.first().map(|s| s.psid()))
        .unwrap_or_else(|| world_sid.psid());

    let restricted_token = create_restricted_token(
        process_token.raw(),
        &restricting_sids,
        default_dacl_sid,
        low_label_sid.psid(),
    )?;

    spawn_and_wait(restricted_token.raw(), plan, &effective_env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_sids_are_deterministic_case_insensitive_and_distinct() {
        let a = workspace_write_sid(Path::new(r"C:\Work\Repo"));
        let b = workspace_write_sid(Path::new(r"c:\work\repo"));
        assert_eq!(a, b);
        assert!(a.starts_with("S-1-4-"), "{a}");

        let tmp = temp_write_sid(Path::new(r"C:\Work\Repo"));
        assert_ne!(a, tmp);
        assert!(tmp.ends_with("-1"), "{tmp}");

        assert!(OwnedSid::from_string(&a).is_ok());
        assert!(OwnedSid::from_string(&tmp).is_ok());
    }

    #[test]
    fn host_probe_reports_restricted_token_prerequisites() {
        assert!(is_available(), "current Windows logon must support restricted tokens");
    }
}
