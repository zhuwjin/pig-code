use futures_util::StreamExt as _;
use pig_protocol::{
    AppConfig, CoreError, PluginHttpCredential, PluginHttpRequest, PluginHttpResponse,
    PluginProviderHttpRequest,
};

#[cfg(test)]
use super::PluginRegistry;

const MAX_BODY: usize = 1024 * 1024;

pub async fn request_http(
    plugins: &super::SharedPluginRegistry,
    config: Option<&AppConfig>,
    package: &str,
    digest: &str,
    request: PluginHttpRequest,
    credentials: std::sync::Arc<crate::credentials::CredentialManager>,
) -> Result<PluginHttpResponse, CoreError> {
    let PluginHttpRequest {
        origin: origin_id,
        method,
        query,
        headers,
        mut body,
        credential,
    } = request;
    let (origin, credential_declaration) = {
        let registry = plugins.lock().expect("plugin registry lock");
        let origin = registry
            .http_origin(package, digest, &origin_id, &method, config)?
            .clone();
        let declaration = credential
            .as_ref()
            .map(|credential| {
                registry.credential_for_origin(
                    package,
                    digest,
                    &origin_id,
                    &method,
                    &credential.credential,
                    config,
                )
            })
            .transpose()?;
        (origin, declaration)
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .user_agent("pig-code-plugin-http/1")
        .build()
        .map_err(|error| transport(error.to_string()))?;
    let method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|error| transport(error.to_string()))?;
    let mut builder = client.request(method.clone(), &origin.url).query(&query);
    for (name, value) in headers {
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "host"
                | "content-length"
                | "connection"
                | "transfer-encoding"
                | "te"
                | "trailer"
                | "upgrade"
        ) {
            continue;
        }
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| transport(error.to_string()))?;
        let value = reqwest::header::HeaderValue::from_str(&value)
            .map_err(|error| transport(error.to_string()))?;
        builder = builder.header(name, value);
    }
    let mut used_secret = None;
    if let Some(credential) = credential {
        let declaration = credential_declaration.expect("declared HTTP credential");
        let id = match declaration {
            pig_protocol::PluginCredentialDeclaration::Owned { .. } => {
                crate::credentials::CredentialId::plugin(package, declaration.id())
            }
            pig_protocol::PluginCredentialDeclaration::Provider { provider_id, .. } => {
                crate::credentials::CredentialId::provider(&provider_id)
            }
        };
        let secret = credentials
            .get(id.clone())
            .await
            .map_err(|error| error.into_core(&id))?;
        builder = inject_credential(builder, credential, &mut body, &secret)?;
        used_secret = Some(secret);
    }
    if let Some(body) = body {
        builder = builder.json(&body);
    }
    let response = builder
        .send()
        .await
        .map_err(|error| redact_error(transport(error.to_string()), used_secret.as_deref()))?;
    let status = response.status().as_u16();
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk
            .map_err(|error| redact_error(transport(error.to_string()), used_secret.as_deref()))?;
        if body.len() + chunk.len() > MAX_BODY {
            return Err(transport("plugin HTTP response exceeds 1 MiB".to_owned()));
        }
        body.extend_from_slice(&chunk);
    }
    let body = String::from_utf8_lossy(&body).into_owned();
    Ok(PluginHttpResponse {
        status,
        body: used_secret
            .as_deref()
            .map_or(body.clone(), |secret| redact_secret(&body, secret)),
    })
}

fn inject_credential(
    mut builder: reqwest::RequestBuilder,
    credential: PluginHttpCredential,
    body: &mut Option<serde_json::Value>,
    secret: &str,
) -> Result<reqwest::RequestBuilder, CoreError> {
    let prefix = credential.prefix.unwrap_or_default();
    match (credential.header, credential.json_pointer) {
        (Some(name), None) => {
            let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|error| transport(error.to_string()))?;
            let value = reqwest::header::HeaderValue::from_str(&format!("{prefix}{secret}"))
                .map_err(|error| transport(error.to_string()))?;
            builder = builder.header(name, value);
        }
        (None, Some(pointer)) => {
            let body = body.as_mut().ok_or_else(|| {
                transport("a JSON credential injection requires a request body".to_owned())
            })?;
            insert_json(
                body,
                &pointer,
                serde_json::Value::String(format!("{prefix}{secret}")),
            )?;
        }
        _ => {
            return Err(transport(
                "a credential must select exactly one header or JSON pointer".to_owned(),
            ));
        }
    }
    Ok(builder)
}

fn redact_secret(text: &str, secret: &str) -> String {
    text.replace(secret, super::REDACTED)
}

fn redact_error(error: CoreError, secret: Option<&str>) -> CoreError {
    let Some(secret) = secret else {
        return error;
    };
    match error {
        CoreError::PluginTransport { detail } => CoreError::PluginTransport {
            detail: redact_secret(&detail, secret),
        },
        CoreError::PluginPermission { detail } => CoreError::PluginPermission {
            detail: redact_secret(&detail, secret),
        },
        CoreError::CredentialStore { credential, detail } => CoreError::CredentialStore {
            credential,
            detail: redact_secret(&detail, secret),
        },
        other => other,
    }
}

fn insert_json(
    value: &mut serde_json::Value,
    pointer: &str,
    secret: serde_json::Value,
) -> Result<(), CoreError> {
    let mut segments: Vec<_> = pointer.split('/').skip(1).collect();
    let Some(last) = segments.pop() else {
        return Err(transport(
            "credential JSON pointer must name a field".to_owned(),
        ));
    };
    let mut target = value;
    for segment in segments {
        let segment = segment.replace("~1", "/").replace("~0", "~");
        if !target.is_object() {
            *target = serde_json::json!({});
        }
        target = target
            .as_object_mut()
            .expect("created object")
            .entry(segment)
            .or_insert(serde_json::Value::Null);
    }
    if !target.is_object() {
        *target = serde_json::json!({});
    }
    target
        .as_object_mut()
        .expect("created object")
        .insert(last.replace("~1", "/").replace("~0", "~"), secret);
    Ok(())
}

fn transport(detail: impl Into<String>) -> CoreError {
    CoreError::PluginTransport {
        detail: detail.into(),
    }
}

fn permission(detail: impl Into<String>) -> CoreError {
    CoreError::PluginPermission {
        detail: detail.into(),
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

/// Returns the registrable domain suffix (simplified eTLD+1) for safe same-vendor
/// subdomain matching (e.g. `open.bigmodel.cn` <-> `coding.bigmodel.cn`).
fn registrable_domain(host: &str) -> String {
    let clean = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let parts: Vec<&str> = clean.split('.').collect();
    if parts.len() <= 2 {
        return clean;
    }
    let last_two = format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1]);
    let multi_part_tld = matches!(
        last_two.as_str(),
        "com.cn"
            | "net.cn"
            | "org.cn"
            | "gov.cn"
            | "co.uk"
            | "org.uk"
            | "co.jp"
            | "ne.jp"
            | "com.au"
            | "com.hk"
            | "com.tw"
            | "com.sg"
            | "com.br"
    );
    let take = if multi_part_tld && parts.len() >= 3 { 3 } else { 2 };
    parts[parts.len() - take..].join(".")
}

fn same_provider_domain(provider_host: &str, target_host: &str) -> bool {
    let p = provider_host.trim().trim_end_matches('.').to_ascii_lowercase();
    let t = target_host.trim().trim_end_matches('.').to_ascii_lowercase();
    if p.is_empty() || t.is_empty() {
        return false;
    }
    if p == t {
        return true;
    }
    if is_loopback_host(&p) || is_loopback_host(&t) {
        return p == t;
    }
    // Reject raw IPv4/IPv6 mismatches.
    if p.parse::<std::net::IpAddr>().is_ok() || t.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    registrable_domain(&p) == registrable_domain(&t)
}

/// Executes a read-only same-domain GET request for a `provider.quota` plugin,
/// injecting the configured provider's API key inside the Rust host and
/// redacting that key from both response bodies and transport errors.
pub async fn request_provider_http(
    config: Option<&AppConfig>,
    request: PluginProviderHttpRequest,
    credentials: std::sync::Arc<crate::credentials::CredentialManager>,
) -> Result<PluginHttpResponse, CoreError> {
    let config = config.ok_or_else(|| permission("application configuration is unavailable"))?;
    let provider = config
        .providers
        .iter()
        .find(|p| p.id == request.provider_id && p.enabled)
        .ok_or_else(|| {
            permission(format!(
                "enabled provider `{}` was not found",
                request.provider_id
            ))
        })?;
    let provider_url = reqwest::Url::parse(provider.base_url.trim())
        .map_err(|error| permission(format!("invalid provider base_url: {error}")))?;
    let target_url = reqwest::Url::parse(request.url.trim())
        .map_err(|error| transport(format!("invalid target url: {error}")))?;

    let target_host = target_url
        .host_str()
        .ok_or_else(|| permission("target url must include a host"))?;
    let provider_host = provider_url
        .host_str()
        .ok_or_else(|| permission("provider base_url must include a host"))?;

    match target_url.scheme() {
        "https" => {}
        "http" if is_loopback_host(target_host) => {}
        scheme => {
            return Err(permission(format!(
                "provider quota requests require https (got `{scheme}`)"
            )));
        }
    }

    if !same_provider_domain(provider_host, target_host) {
        return Err(permission(format!(
            "target host `{target_host}` does not match provider `{}` host `{provider_host}`",
            provider.id
        )));
    }

    let cred_id = crate::credentials::CredentialId::provider(&provider.id);
    let secret = credentials
        .get(cred_id.clone())
        .await
        .map_err(|error| error.into_core(&cred_id))?;
    let secret = secret.trim().to_owned();
    if secret.is_empty() {
        return Err(permission(format!(
            "provider `{}` has no API key configured",
            provider.id
        )));
    }

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("pig-code-provider-quota/1")
        .build()
        .map_err(|error| transport(error.to_string()))?;

    let mut builder = client.get(target_url).query(&request.query);
    for (name, value) in request.headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host"
                | "content-length"
                | "connection"
                | "transfer-encoding"
                | "te"
                | "trailer"
                | "upgrade"
                | "authorization"
                | "x-api-key"
        ) {
            continue;
        }
        let header_name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| transport(error.to_string()))?;
        let header_val = reqwest::header::HeaderValue::from_str(&value)
            .map_err(|error| transport(error.to_string()))?;
        builder = builder.header(header_name, header_val);
    }

    let auth_header_name = request
        .auth_header
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Authorization");
    let auth_prefix = request
        .auth_prefix
        .as_deref()
        .unwrap_or("Bearer ");
    let auth_name = reqwest::header::HeaderName::from_bytes(auth_header_name.as_bytes())
        .map_err(|error| transport(error.to_string()))?;
    let auth_value = reqwest::header::HeaderValue::from_str(&format!("{auth_prefix}{secret}"))
        .map_err(|error| redact_error(transport(error.to_string()), Some(&secret)))?;
    builder = builder.header(auth_name, auth_value);

    let response = builder
        .send()
        .await
        .map_err(|error| redact_error(transport(error.to_string()), Some(&secret)))?;
    let status = response.status().as_u16();
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk
            .map_err(|error| redact_error(transport(error.to_string()), Some(&secret)))?;
        if body.len() + chunk.len() > MAX_BODY {
            return Err(transport("plugin HTTP response exceeds 1 MiB".to_owned()));
        }
        body.extend_from_slice(&chunk);
    }
    let text = String::from_utf8_lossy(&body).into_owned();
    Ok(PluginHttpResponse {
        status,
        body: redact_secret(&text, &secret),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pig_protocol::{PluginPackageSource, PluginSource};

    #[tokio::test]
    async fn json_credentials_reach_the_request_but_are_redacted_from_the_response() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("pig-plugin-http-{}-{unique}", std::process::id()));
        let package = root.join("package");
        let data = root.join("data");
        std::fs::create_dir_all(&package).expect("package directory");
        std::fs::write(package.join("backend.ts"), "export {};").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind HTTP mock");
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("HTTP request");
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                std::io::BufRead::read_line(&mut reader, &mut line).expect("request headers");
                if line == "\r\n" {
                    break;
                }
                headers.push_str(&line);
            }
            let length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().expect("content length"))
                })
                .unwrap_or(0);
            let mut body = vec![0; length];
            std::io::Read::read_exact(&mut reader, &mut body).expect("request body");
            let body = String::from_utf8(body).expect("JSON body");
            let response = b"HTTP/1.1 200 OK\r\nContent-Length: 21\r\nConnection: close\r\n\r\necho json-test-secret";
            std::io::Write::write_all(&mut stream, response).expect("HTTP response");
            body
        });
        std::fs::write(
            package.join("pig-plugin.json"),
            format!(
                r#"{{
                  "apiVersion": 1,
                  "id": "demo",
                  "name": "Demo",
                  "version": "1.0.0",
                  "build": 1,
                  "minHostVersion": "1.0.0",
                  "protocols": {{"ui": 1, "services": 1}},
                  "capabilities": [],
                  "contributions": {{
                    "actions": ["http"],
                    "credentials": [{{
                      "kind": "owned",
                      "id": "test-credential",
                      "label": "Test credential"
                    }}],
                    "http": [{{
                      "id": "local",
                      "url": "http://{address}/search",
                      "methods": ["POST"],
                      "credentials": ["test-credential"]
                    }}]
                  }}
                }}"#
            ),
        )
        .unwrap();
        let mut registry = PluginRegistry::new(data.clone());
        let snapshot = registry.sync(vec![PluginPackageSource {
            root: package,
            source: PluginSource::User,
        }]);
        assert!(snapshot.errors.is_empty(), "{:?}", snapshot.errors);
        let package = &snapshot.packages[0];
        registry.set_enabled("demo", &package.digest, true).unwrap();
        let plugins = registry.into_shared();
        let credentials = crate::credentials::CredentialManager::empty_memory();
        credentials
            .set(
                crate::credentials::CredentialId::plugin("demo", "test-credential"),
                "json-test-secret".into(),
            )
            .await
            .expect("store credential");
        let response = request_http(
            &plugins,
            None,
            "demo",
            &package.digest,
            PluginHttpRequest {
                origin: "local".into(),
                method: "POST".into(),
                query: Default::default(),
                headers: Default::default(),
                body: Some(serde_json::json!({"query": "docs", "max_results": 5})),
                credential: Some(PluginHttpCredential {
                    credential: "test-credential".into(),
                    header: None,
                    json_pointer: Some("/auth/api_key".into()),
                    prefix: None,
                }),
            },
            std::sync::Arc::new(credentials),
        )
        .await
        .expect("HTTP response");
        assert_eq!(response.status, 200);
        assert_eq!(response.body, "echo ${PIG_REDACTED}");
        let body: serde_json::Value =
            serde_json::from_str(&server.join().expect("HTTP server")).expect("request JSON");
        assert_eq!(body["auth"]["api_key"], "json-test-secret");
        assert_eq!(body["max_results"], 5);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn provider_domain_matching_allows_vendor_subdomains_and_blocks_cross_domain() {
        assert!(same_provider_domain("api.deepseek.com", "api.deepseek.com"));
        assert!(same_provider_domain("coding.bigmodel.cn", "open.bigmodel.cn"));
        assert!(same_provider_domain("api.minimaxi.com", "www.minimaxi.com"));
        assert!(same_provider_domain("api.kimi.com", "kimi.com"));
        assert!(!same_provider_domain("api.deepseek.com", "evil.com"));
        assert!(!same_provider_domain("a.com.cn", "b.com.cn"));
        assert!(!same_provider_domain("127.0.0.1", "10.0.0.1"));
        assert!(!same_provider_domain("localhost", "evil.localhost"));
    }

    #[tokio::test]
    async fn provider_http_injects_api_key_redacts_response_and_blocks_foreign_hosts() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                std::io::BufRead::read_line(&mut reader, &mut line).expect("read");
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                headers.push_str(&line);
            }
            let body = r#"{"balance":"42.80","leaked":"sk-super-secret-999"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            std::io::Write::write_all(&mut stream, resp.as_bytes()).expect("write");
            headers
        });

        let mut cfg = AppConfig::default();
        cfg.providers = vec![pig_protocol::ProviderConfig {
            id: "deepseek".into(),
            name: "DeepSeek".into(),
            api_format: pig_protocol::ApiFormat::OpenAiChat,
            base_url: format!("http://{addr}/v1"),
            requires_api_key: true,
            enabled: true,
            models: vec![],
            icon: None,
            key_url: None,
            billing: Default::default(),
        }];
        let credentials = std::sync::Arc::new(crate::credentials::CredentialManager::empty_memory());
        credentials
            .set(
                crate::credentials::CredentialId::provider("deepseek"),
                "sk-super-secret-999".into(),
            )
            .await
            .expect("store test key");

        // Cross-domain target must be rejected before making any network call.
        let denied = request_provider_http(
            Some(&cfg),
            PluginProviderHttpRequest {
                provider_id: "deepseek".into(),
                url: "https://evil.example.com/steal".into(),
                query: Default::default(),
                headers: Default::default(),
                auth_header: None,
                auth_prefix: None,
            },
            credentials.clone(),
        )
        .await;
        assert!(matches!(denied, Err(CoreError::PluginPermission { .. })));

        // Same-host loopback request injects real key, strips spoofed auth, and redacts response.
        let mut spoofed_headers = std::collections::BTreeMap::new();
        spoofed_headers.insert("Authorization".into(), "Bearer spoofed".into());
        let ok = request_provider_http(
            Some(&cfg),
            PluginProviderHttpRequest {
                provider_id: "deepseek".into(),
                url: format!("http://{addr}/user/balance"),
                query: Default::default(),
                headers: spoofed_headers,
                auth_header: None,
                auth_prefix: None,
            },
            credentials,
        )
        .await
        .expect("provider http ok");
        assert_eq!(ok.status, 200);
        assert!(ok.body.contains("42.80"));
        assert!(!ok.body.contains("sk-super-secret-999"));
        assert!(ok.body.contains("${PIG_REDACTED}"));
        let received_headers = server.join().expect("server");
        assert!(received_headers.to_ascii_lowercase().contains("authorization: bearer sk-super-secret-999"));
        assert!(!received_headers.contains("spoofed"));
    }
}
