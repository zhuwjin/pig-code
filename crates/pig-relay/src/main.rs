use std::net::SocketAddr;
use std::path::PathBuf;

use pig_relay::{OAuthConfig, OAuthProviderConfig, RelayServerConfig, serve_with_ready};
use tokio::sync::oneshot;

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn parse_env_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut bind: SocketAddr = env_non_empty("PIG_RELAY_BIND")
        .as_deref()
        .unwrap_or("0.0.0.0:8787")
        .parse()?;
    let mut data_dir = env_non_empty("PIG_RELAY_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| pig_utils::data_dir().join("relay"));
    let mut public_url: Option<String> = env_non_empty("PIG_RELAY_PUBLIC_URL");
    let allow_registration_default = env_non_empty("PIG_RELAY_ALLOW_REGISTRATION")
        .and_then(|value| parse_env_bool(&value))
        .unwrap_or(true);
    let mut allow_password_registration = env_non_empty("PIG_RELAY_ALLOW_PASSWORD_REGISTRATION")
        .and_then(|value| parse_env_bool(&value))
        .unwrap_or(allow_registration_default);
    let mut allow_oauth_registration = env_non_empty("PIG_RELAY_ALLOW_OAUTH_REGISTRATION")
        .and_then(|value| parse_env_bool(&value))
        .unwrap_or(allow_registration_default);
    let google_oauth = match (
        env_non_empty("PIG_RELAY_GOOGLE_CLIENT_ID"),
        env_non_empty("PIG_RELAY_GOOGLE_CLIENT_SECRET"),
    ) {
        (Some(id), Some(secret)) => Some(OAuthProviderConfig::google(id, secret)),
        _ => None,
    };
    let github_oauth = match (
        env_non_empty("PIG_RELAY_GITHUB_CLIENT_ID"),
        env_non_empty("PIG_RELAY_GITHUB_CLIENT_SECRET"),
    ) {
        (Some(id), Some(secret)) => Some(OAuthProviderConfig::github(id, secret)),
        _ => None,
    };

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => {
                if let Some(value) = args.next() {
                    bind = value.parse()?;
                }
            }
            "--data-dir" => {
                if let Some(value) = args.next() {
                    data_dir = PathBuf::from(value);
                }
            }
            "--public-url" => {
                public_url = args.next().filter(|value| !value.trim().is_empty());
            }
            "--no-register" => {
                allow_password_registration = false;
                allow_oauth_registration = false;
            }
            "--no-password-register" => {
                allow_password_registration = false;
            }
            "--version" | "-V" => {
                println!("pig-relay {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                println!(
                    "pig-relay {} — zero-retention account & remote-control relay for Pig Code\n\n\
                     USAGE:\n  pig-relay [OPTIONS]\n\n\
                     OPTIONS:\n  \
                       --bind <ADDR>         Listen address (env: PIG_RELAY_BIND, default: 0.0.0.0:8787)\n  \
                       --data-dir <DIR>      SQLite metadata directory (env: PIG_RELAY_DATA_DIR, default: ~/.pigcode/relay)\n  \
                       --public-url <URL>    Public base URL for device-code verification links (env: PIG_RELAY_PUBLIC_URL)\n  \
                       --no-register           Disable all new account registration (env: PIG_RELAY_ALLOW_REGISTRATION=false)\n  \
                       --no-password-register  Disable password registration while still allowing OAuth sign-up\n  \
                                               (env: PIG_RELAY_ALLOW_PASSWORD_REGISTRATION=false, PIG_RELAY_ALLOW_OAUTH_REGISTRATION=true)\n  \
                       -V, --version         Print version information\n  \
                       -h, --help            Print this help message\n\n\
                     OAUTH ENVIRONMENT VARIABLES (OPTIONAL):\n  \
                       PIG_RELAY_GOOGLE_CLIENT_ID / PIG_RELAY_GOOGLE_CLIENT_SECRET\n  \
                       PIG_RELAY_GITHUB_CLIENT_ID / PIG_RELAY_GITHUB_CLIENT_SECRET",
                    env!("CARGO_PKG_VERSION")
                );
                return Ok(());
            }
            other => {
                if let Some(value) = other.strip_prefix("--bind=") {
                    bind = value.parse()?;
                } else if let Some(value) = other.strip_prefix("--data-dir=") {
                    data_dir = PathBuf::from(value);
                } else if let Some(value) = other.strip_prefix("--public-url=") {
                    public_url = (!value.trim().is_empty()).then(|| value.to_string());
                } else {
                    eprintln!("unknown argument: {other}");
                    std::process::exit(2);
                }
            }
        }
    }

    let (ready_tx, ready_rx) = oneshot::channel();
    let config = RelayServerConfig {
        bind,
        data_dir,
        public_url,
        allow_password_registration,
        allow_oauth_registration,
        oauth: OAuthConfig {
            google: google_oauth,
            github: github_oauth,
        },
    };
    let server = tokio::spawn(serve_with_ready(config, Some(ready_tx)));
    if let Ok(addr) = ready_rx.await {
        println!("pig-relay listening on http://{addr}");
    }
    match server.await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error.into()),
        Err(error) => Err(error.into()),
    }
}
