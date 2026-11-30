//! Standalone `pig-exec-server` binary entry point (NDJSON JSON-RPC over stdio).
//!
//! Mirrors Codex's `codex-exec-server`: reuses `pig-core`'s native `LocalFileSystem`,
//! `LocalProcessService`, and OS sandbox enforcement directly on the target host
//! without storing model API keys, session rollouts, or Bot memories on the target.

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("pig-exec-server {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let sandbox_enabled = !args.iter().any(|a| a == "--no-sandbox");
    if args.iter().any(|a| a == "--capabilities") {
        let handler = pig_exec_server::ExecServerHandler::with_sandbox(sandbox_enabled);
        println!("{}", serde_json::to_string_pretty(&handler.capabilities())?);
        return Ok(());
    }
    pig_exec_server::server::serve_stdio_with_sandbox(sandbox_enabled).await?;
    Ok(())
}
