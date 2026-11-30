//! Standalone Codex-style remote execution server (`pig-exec-server`) and
//! `ExecutionEnvironment` backends (`ExecServerClient`, `DockerEnv`, `WslEnv`, `SshEnv`).

pub mod backends;
pub mod client;
pub mod protocol;
pub mod server;

pub use backends::{DockerEnv, ShellTransport, ShellTransportEnv, SshEnv, WslEnv};
pub use client::ExecServerClient;
pub use server::{ExecServerHandler, serve_stdio, serve_streams};
