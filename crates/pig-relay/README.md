# pig-relay

Zero-retention account, device discovery, and WebSocket remote-control relay for Pig Code.

## Quick Deploy with Docker Compose + Caddy (Automatic HTTPS)

1. Point your domain's DNS `A` / `AAAA` record to your server and allow TCP ports `80` and `443` (plus optional UDP `443` for HTTP/3).
2. Download the deploy bundle from GitHub Releases (or enter `crates/pig-relay/` in this repo):
   ```sh
   cp .env.example .env
   ```
3. Edit `.env` and set `RELAY_DOMAIN=relay.yourdomain.com`.
4. Start `pig-relay` and Caddy:
   ```sh
   docker compose up -d --build
   ```
   The default `Dockerfile` downloads the prebuilt static Linux `musl` binary from GitHub Releases (no Rust compilation on the server).
5. After creating your account(s), set `PIG_RELAY_ALLOW_REGISTRATION=false` in `.env` and run `docker compose up -d` to close public signups.

### Building from Local Source

If you want to build `pig-relay` directly from a local git checkout instead of downloading a GitHub Release binary:

```sh
docker compose -f docker-compose.yml -f docker-compose.source.yml up -d --build
```

## Environment Variables & CLI Flags

| Environment Variable | CLI Flag | Default | Description |
| :--- | :--- | :--- | :--- |
| `PIG_RELAY_BIND` | `--bind <ADDR>` | `0.0.0.0:8787` | Listen address |
| `PIG_RELAY_DATA_DIR` | `--data-dir <DIR>` | `~/.pigcode/relay` | Directory for SQLite metadata (`relay.db`) |
| `PIG_RELAY_PUBLIC_URL` | `--public-url <URL>` | _(none)_ | Public base URL used in device-code verification links |
| `PIG_RELAY_ALLOW_REGISTRATION` | `--no-register` | `true` | Default toggle for all new account registration |
| `PIG_RELAY_ALLOW_PASSWORD_REGISTRATION` | `--no-password-register` | _(follows above)_ | Allow or disable password registration independently |
| `PIG_RELAY_ALLOW_OAUTH_REGISTRATION` | _(env only)_ | _(follows above)_ | Allow or disable new user creation via Google / GitHub OAuth |
| `PIG_RELAY_GOOGLE_CLIENT_ID` / `PIG_RELAY_GOOGLE_CLIENT_SECRET` | _(env only)_ | _(disabled)_ | Enable Google OAuth sign-in (`https://<domain>/api/v1/auth/oauth/google/callback`) |
| `PIG_RELAY_GITHUB_CLIENT_ID` / `PIG_RELAY_GITHUB_CLIENT_SECRET` | _(env only)_ | _(disabled)_ | Enable GitHub OAuth sign-in (`https://<domain>/api/v1/auth/oauth/github/callback`) |
