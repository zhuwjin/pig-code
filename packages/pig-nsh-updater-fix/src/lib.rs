//! Temporary Cargo feature bridge for NSH 0.10.0.
//!
//! In NSH 0.10.0, `nsh-platform-{windows,ios,android}` define
//! `updater = ["nsh-core/updater"]` without forwarding `"nsh-engine/updater"`.
//! As a result, `UpdaterOverNetwork::host_profile` in `nsh-engine` is compiled
//! out and falls back to `HostProfile::new(RUNTIME_VERSION)` with empty `parts`,
//! rejecting any runtime-downloaded `.nshpkg` extension that requires optional
//! runtime parts (such as `plot`, `editor`, `term`, `diff`, etc.).
//!
//! Depending on this crate from an app's `nsh.json` unifies `nsh-engine/updater`
//! into the generated runner workspace so `UpdaterOverNetwork::host_profile`
//! reports the host's real linked parts and native modules.
//!
//! Remove this crate and its `nsh.json` dependency entries once upstream NSH
//! forwards `nsh-engine/updater` from the platform crates.

use nsh_core::prelude::*;

#[native_module("pig-nsh-updater-fix")]
fn native_exports(_registry: &mut Registry) {}
