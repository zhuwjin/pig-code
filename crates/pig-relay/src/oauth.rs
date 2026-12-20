use serde::Deserialize;

use crate::auth::pkce_code_challenge;
use crate::store::OAuthProfile;

pub const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_USERINFO_URL: &str = "https://openidconnect.googleapis.com/v1/userinfo";

pub const GITHUB_AUTH_URL: &str = "https://github.com/login/oauth/authorize";
pub const GITHUB_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
pub const GITHUB_USERINFO_URL: &str = "https://api.github.com/user";
pub const GITHUB_EMAILS_URL: &str = "https://api.github.com/user/emails";

#[derive(Clone, Debug)]
pub struct OAuthProviderConfig {
    pub client_id: String,
    pub client_secret: String,
    pub auth_url: String,
    pub token_url: String,
    pub userinfo_url: String,
    pub emails_url: Option<String>,
}

impl OAuthProviderConfig {
    pub fn google(client_id: String, client_secret: String) -> Self {
        Self {
            client_id,
            client_secret,
            auth_url: GOOGLE_AUTH_URL.to_string(),
            token_url: GOOGLE_TOKEN_URL.to_string(),
            userinfo_url: GOOGLE_USERINFO_URL.to_string(),
            emails_url: None,
        }
    }

    pub fn github(client_id: String, client_secret: String) -> Self {
        Self {
            client_id,
            client_secret,
            auth_url: GITHUB_AUTH_URL.to_string(),
            token_url: GITHUB_TOKEN_URL.to_string(),
            userinfo_url: GITHUB_USERINFO_URL.to_string(),
            emails_url: Some(GITHUB_EMAILS_URL.to_string()),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct OAuthConfig {
    pub google: Option<OAuthProviderConfig>,
    pub github: Option<OAuthProviderConfig>,
}

impl OAuthConfig {
    pub fn provider(&self, name: &str) -> Option<&OAuthProviderConfig> {
        match name {
            "google" => self.google.as_ref(),
            "github" => self.github.as_ref(),
            _ => None,
        }
    }
}

pub fn build_authorize_url(
    provider: &str,
    cfg: &OAuthProviderConfig,
    redirect_uri: &str,
    state: &str,
    pkce_verifier: &str,
) -> Result<String, String> {
    let mut parsed =
        url::Url::parse(&cfg.auth_url).map_err(|error| format!("invalid auth_url: {error}"))?;
    {
        let mut pairs = parsed.query_pairs_mut();
        pairs.append_pair("client_id", &cfg.client_id);
        pairs.append_pair("redirect_uri", redirect_uri);
        pairs.append_pair("state", state);
        match provider {
            "google" => {
                let challenge = pkce_code_challenge(pkce_verifier);
                pairs.append_pair("response_type", "code");
                pairs.append_pair("scope", "openid email profile");
                pairs.append_pair("code_challenge", &challenge);
                pairs.append_pair("code_challenge_method", "S256");
                pairs.append_pair("prompt", "select_account");
            }
            "github" => {
                pairs.append_pair("scope", "read:user user:email");
            }
            other => return Err(format!("unsupported OAuth provider `{other}`")),
        }
    }
    Ok(parsed.into())
}

#[derive(Deserialize)]
struct OAuthTokenResponse {
    access_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct GoogleUserInfo {
    sub: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    picture: Option<String>,
}

#[derive(Deserialize)]
struct GitHubUserInfo {
    id: u64,
    login: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct GitHubEmail {
    email: String,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    verified: bool,
}

pub async fn exchange_code_for_profile(
    http: &reqwest::Client,
    provider: &str,
    cfg: &OAuthProviderConfig,
    code: &str,
    redirect_uri: &str,
    pkce_verifier: &str,
) -> Result<OAuthProfile, String> {
    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", &cfg.client_id),
        ("client_secret", &cfg.client_secret),
        ("code", code),
        ("redirect_uri", redirect_uri),
    ];
    if provider == "google" {
        form.push(("grant_type", "authorization_code"));
        form.push(("code_verifier", pkce_verifier));
    }

    let token_resp = http
        .post(&cfg.token_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, "pig-relay")
        .form(&form)
        .send()
        .await
        .map_err(|error| format!("OAuth token request failed: {error}"))?;
    let status = token_resp.status();
    let token_body: OAuthTokenResponse = token_resp
        .json()
        .await
        .map_err(|error| format!("failed to parse OAuth token response ({status}): {error}"))?;
    if !status.is_success() || token_body.error.is_some() {
        let detail = token_body
            .error_description
            .or(token_body.error)
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(format!("OAuth token exchange rejected: {detail}"));
    }
    let access_token = token_body
        .access_token
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "OAuth provider did not return an access_token".to_string())?;

    match provider {
        "google" => {
            let resp = http
                .get(&cfg.userinfo_url)
                .bearer_auth(&access_token)
                .header(reqwest::header::USER_AGENT, "pig-relay")
                .send()
                .await
                .map_err(|error| format!("failed to fetch Google profile: {error}"))?;
            if !resp.status().is_success() {
                return Err(format!("Google userinfo returned HTTP {}", resp.status()));
            }
            let info: GoogleUserInfo = resp
                .json()
                .await
                .map_err(|error| format!("failed to decode Google profile: {error}"))?;
            Ok(OAuthProfile {
                provider: "google".to_string(),
                provider_user_id: info.sub,
                email: info.email,
                login: None,
                display_name: info.name,
                avatar_url: info.picture,
            })
        }
        "github" => {
            let resp = http
                .get(&cfg.userinfo_url)
                .bearer_auth(&access_token)
                .header(reqwest::header::ACCEPT, "application/vnd.github+json")
                .header(reqwest::header::USER_AGENT, "pig-relay")
                .send()
                .await
                .map_err(|error| format!("failed to fetch GitHub profile: {error}"))?;
            if !resp.status().is_success() {
                return Err(format!("GitHub userinfo returned HTTP {}", resp.status()));
            }
            let info: GitHubUserInfo = resp
                .json()
                .await
                .map_err(|error| format!("failed to decode GitHub profile: {error}"))?;
            let mut email = info.email.filter(|value| !value.trim().is_empty());
            if email.is_none()
                && let Some(emails_url) = &cfg.emails_url
                && let Ok(email_resp) = http
                    .get(emails_url)
                    .bearer_auth(&access_token)
                    .header(reqwest::header::ACCEPT, "application/vnd.github+json")
                    .header(reqwest::header::USER_AGENT, "pig-relay")
                    .send()
                    .await
                && email_resp.status().is_success()
                && let Ok(list) = email_resp.json::<Vec<GitHubEmail>>().await
            {
                email = list
                    .iter()
                    .find(|item| item.primary && item.verified)
                    .or_else(|| list.iter().find(|item| item.verified))
                    .or_else(|| list.first())
                    .map(|item| item.email.clone());
            }
            Ok(OAuthProfile {
                provider: "github".to_string(),
                provider_user_id: info.id.to_string(),
                email,
                login: Some(info.login),
                display_name: info.name,
                avatar_url: info.avatar_url,
            })
        }
        other => Err(format!("unsupported OAuth provider `{other}`")),
    }
}

/// Allowlisted native app callback URI handled by `nsh-oauth2` on Desktop, iOS, and Android.
pub const NATIVE_OAUTH_CALLBACK_URI: &str = "pigcode://oauth/callback";

/// Sanitize a client-supplied post-login redirect path so open redirects are impossible.
pub fn sanitize_return_to(raw: Option<&str>) -> String {
    let Some(value) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return "/".to_string();
    };
    if value == NATIVE_OAUTH_CALLBACK_URI {
        return NATIVE_OAUTH_CALLBACK_URI.to_string();
    }
    if !value.starts_with('/') || value.starts_with("//") || value.contains("://") {
        return "/".to_string();
    }
    if value.chars().any(|ch| ch.is_control() || ch == '#') {
        return "/".to_string();
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::{NATIVE_OAUTH_CALLBACK_URI, sanitize_return_to};

    #[test]
    fn sanitize_return_to_allows_relative_paths_and_native_callback_only() {
        assert_eq!(sanitize_return_to(None), "/");
        assert_eq!(sanitize_return_to(Some("/settings")), "/settings");
        assert_eq!(
            sanitize_return_to(Some(NATIVE_OAUTH_CALLBACK_URI)),
            NATIVE_OAUTH_CALLBACK_URI
        );
        assert_eq!(sanitize_return_to(Some("pigcode://evil/callback")), "/");
        assert_eq!(sanitize_return_to(Some("https://evil.example/")), "/");
        assert_eq!(sanitize_return_to(Some("//evil.example/")), "/");
    }
}
