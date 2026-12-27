//! Settings › Package registries: the company's Docker registry, pip index
//! and npm registry (`package_registries:` in settings.yaml). Each names a
//! Lock box entry, never a secret; the egress proxy adds it
//! ([`super::registry_proxy`]). Saved only when each named entry can serve
//! its registry, so a wrong entry shows here, not at the first install.

use reqwest::Url;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::services::domain::settings::PackageRegistries;
use crate::services::AppState;

/// The registries set now
pub fn settings(state: &AppState) -> PackageRegistries {
    state
        .store()
        .read(|repo| repo.settings().package_registries().clone())
}

/// Saves the registries (settings.yaml, validated by the domain), after
/// checking each named Lock box entry against its registry's URL
pub async fn save_settings(state: &AppState, registries: PackageRegistries) -> Result<(), String> {
    use crate::services::domain::EntityKind;
    use crate::services::repos::SingletonRepository;

    let registries = registries.validated().map_err(|e| e.to_string())?;
    if let Some(path) = &registries.ca_file {
        super::company_ca::load(path)?;
    }
    for (label, upstream) in [("pip", &registries.pip), ("npm", &registries.npm)] {
        let Some(upstream) = upstream else {
            continue;
        };
        let url = Url::parse(&upstream.url).map_err(|e| format!("The {label} URL: {e}"))?;
        crate::services::lock_box::check_registry_entry(state, &upstream.entry, &url)
            .await
            .map_err(|e| format!("The {label} registry: {e}"))?;
    }
    let mut settings = state.store().read(|repo| repo.settings().clone());
    settings
        .set_package_registries(registries)
        .map_err(|e| e.to_string())?;
    let store = state.store().clone();
    tokio::task::spawn_blocking(move || {
        store.repos().settings.save(&settings)?;
        store.commit(EntityKind::Settings, "settings")?;
        Ok::<_, String>(())
    })
    .await
    .map_err(|e| format!("Settings write failed: {e}"))?
}

/// Which registry Settings' Test button checks
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RegistryKind {
    Docker,
    Pip,
    Npm,
}

/// What a registry test found, in words for the person
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RegistryTest {
    /// The registry answered and the sign-in or Lock box entry worked
    pub ok: bool,
    pub message: String,
}

impl RegistryTest {
    fn ok(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
        }
    }

    fn failed(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
        }
    }
}

/// A small image every registry mirror can be asked for
const DOCKER_TEST_IMAGE: &str = "hello-world:latest";
/// A small package's page on each index
const PIP_TEST_PATH: &str = "/simple/pip/";
const NPM_TEST_PATH: &str = "/left-pad";
const DOCKER_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const FETCH_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const PROXY_NOT_RUNNING: &str = "Nandi's egress proxy isn't running yet. Try again in a moment.";

/// Checks one registry as an install would use it. Docker: the host's own
/// `docker manifest inspect` (the person's `docker login`). pip and npm: a
/// small package's page, fetched through the egress proxy like a container
/// would, with a temporary token, so the Lock box entry and the registry's
/// URL are tested too.
pub async fn test_registry(state: &AppState, kind: RegistryKind) -> Result<RegistryTest, String> {
    let registries = settings(state);
    let (label, set, host, path) = match kind {
        RegistryKind::Docker => {
            let Some(registry) = registries.docker.as_deref() else {
                return Ok(RegistryTest::failed("No Docker registry is set."));
            };
            return Ok(test_docker(registry).await);
        }
        RegistryKind::Pip => (
            "pip",
            registries.pip.is_some(),
            super::registry_proxy::PIP_HOST,
            PIP_TEST_PATH,
        ),
        RegistryKind::Npm => (
            "npm",
            registries.npm.is_some(),
            super::registry_proxy::NPM_HOST,
            NPM_TEST_PATH,
        ),
    };
    if !set {
        return Ok(RegistryTest::failed(format!("No {label} registry is set.")));
    }
    Ok(test_through_proxy(label, host, path).await)
}

/// `docker manifest inspect` of the test image on the Docker registry
async fn test_docker(registry: &str) -> RegistryTest {
    let reference = format!("{registry}/{DOCKER_TEST_IMAGE}");
    let mut command = crate::services::images::layer::docker_command();
    command
        .args(["manifest", "inspect", "--", &reference])
        .stdin(std::process::Stdio::null());
    let output = match tokio::time::timeout(DOCKER_TEST_TIMEOUT, command.output()).await {
        Err(_) => {
            return RegistryTest::failed(format!(
                "{registry} didn't answer in {} seconds. Check the address and the network.",
                DOCKER_TEST_TIMEOUT.as_secs()
            ))
        }
        Ok(Err(e)) => return RegistryTest::failed(format!("Docker didn't run: {e}")),
        Ok(Ok(output)) => output,
    };
    if output.status.success() {
        return RegistryTest::ok(format!(
            "{registry} answered and your Docker sign-in works."
        ));
    }
    docker_test_problem(registry, String::from_utf8_lossy(&output.stderr).trim())
}

/// A failed `docker manifest inspect`, by what Docker said (in the style of
/// the layer's `pull_problem`). A missing test image still shows the
/// registry answered and the sign-in worked.
fn docker_test_problem(registry: &str, detail: &str) -> RegistryTest {
    let text = detail.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    let host = registry.split('/').next().unwrap_or(registry);
    if has(&["no such host", "server misbehaving", "name resolution"]) {
        RegistryTest::failed(format!(
            "Can't find {host}. Check the address in Settings, and that you're on the company network or VPN."
        ))
    } else if has(&["x509", "certificate", "tls:", "tls handshake"]) {
        RegistryTest::failed(format!(
            "{host}'s certificate isn't trusted by Docker on this computer ({detail}). Ask IT for the company root certificate and add it to Docker."
        ))
    } else if has(&[
        "unauthorized",
        "authentication required",
        "denied",
        "no basic auth",
        "403 forbidden",
    ]) {
        RegistryTest::failed(format!(
            "{host} wants a sign-in. Run `docker login {host}` on this computer, then test again. Nandi uses your Docker sign-in and never stores it."
        ))
    } else if has(&[
        "no such manifest",
        "manifest unknown",
        "name unknown",
        "not found",
        "404",
    ]) {
        RegistryTest::ok(format!(
            "{host} answered and your sign-in works, but it holds no {DOCKER_TEST_IMAGE}. Pull one of your own images to be sure."
        ))
    } else if has(&["connection refused", "i/o timeout", "no route", "dial tcp"]) {
        RegistryTest::failed(format!(
            "{host} isn't reachable ({detail}). Check the address, the port and the VPN."
        ))
    } else {
        RegistryTest::failed(format!("{host} said: {detail}"))
    }
}

/// Fetches `path` on a registry's virtual host through this process's proxy,
/// as a container's pip or npm would, with a temporary token
async fn test_through_proxy(label: &str, host: &str, path: &str) -> RegistryTest {
    let port = super::proxy_port();
    let session = match super::build_registries::start("test") {
        Ok(Some(session)) if port != 0 => session,
        Ok(_) => return RegistryTest::failed(PROXY_NOT_RUNNING),
        Err(message) => return RegistryTest::failed(message),
    };
    let client = reqwest::Proxy::http(session.proxy_address(port)).and_then(|proxy| {
        reqwest::Client::builder()
            .proxy(proxy)
            .timeout(FETCH_TEST_TIMEOUT)
            .build()
    });
    let client = match client {
        Ok(client) => client,
        Err(e) => {
            return RegistryTest::failed(format!("The test couldn't start: {}", e.without_url()))
        }
    };
    let reply = client
        .get(format!("http://{host}{path}"))
        .header("accept", "application/json, text/html")
        .send()
        .await;
    match reply {
        Ok(response) => {
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            registry_reply(label, status, &body)
        }
        Err(e) => RegistryTest::failed(format!("The test failed: {}", e.without_url())),
    }
}

/// What the proxy's answer to the test fetch says. The proxy puts its
/// reasons in `{"error": ...}` (a Lock box entry that asks each time, a
/// locked box, a redirect to another host).
fn registry_reply(label: &str, status: u16, body: &str) -> RegistryTest {
    let reason = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string))
        .unwrap_or_else(|| {
            body.chars()
                .take(200)
                .collect::<String>()
                .trim()
                .to_string()
        });
    match status {
        200..=299 => RegistryTest::ok(format!(
            "The {label} registry answered and its Lock box entry works."
        )),
        401 => RegistryTest::failed(format!(
            "The {label} registry refused the Lock box entry. Check the entry's token."
        )),
        404 => RegistryTest::failed(format!(
            "The {label} registry answered, but its address looks wrong: the test package isn't there. Check the URL in Settings."
        )),
        _ if reason.is_empty() => RegistryTest::failed(format!(
            "The {label} registry answered with status {status}."
        )),
        _ => RegistryTest::failed(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_registry_explains_a_missing_docker_login() {
        let result = docker_test_problem(
            "registry.example.com/team",
            "unauthorized: authentication required",
        );
        assert!(!result.ok);
        assert!(
            result.message.contains("docker login registry.example.com"),
            "{}",
            result.message
        );
        assert!(!result.message.contains("/team"), "login takes the host");
    }

    #[test]
    fn test_registry_names_dns_and_tls_problems() {
        let dns = docker_test_problem(
            "r.example.com",
            "dial tcp: lookup r.example.com: no such host",
        );
        assert!(
            !dns.ok && dns.message.contains("Can't find r.example.com"),
            "{dns:?}"
        );
        let tls = docker_test_problem(
            "r.example.com",
            "x509: certificate signed by unknown authority",
        );
        assert!(!tls.ok && tls.message.contains("certificate"), "{tls:?}");
    }

    #[test]
    fn a_missing_test_image_still_shows_the_registry_answered() {
        let result = docker_test_problem("r.example.com", "manifest unknown");
        assert!(result.ok, "{result:?}");
    }

    #[test]
    fn the_proxy_s_reason_reaches_the_person() {
        let reply = registry_reply(
            "npm",
            403,
            r#"{"error":"The npm registry's token wasn't added: the Lock box is locked"}"#,
        );
        assert!(
            !reply.ok && reply.message.contains("Lock box is locked"),
            "{reply:?}"
        );
        assert!(registry_reply("pip", 200, "<html>").ok);
        assert!(registry_reply("pip", 401, "")
            .message
            .contains("refused the Lock box entry"));
    }

    use crate::services::lock_box::tests::state_with_agent;

    #[tokio::test]
    async fn a_ca_file_with_a_private_key_is_not_saved() {
        let state = state_with_agent();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ca-with-key.pem");
        std::fs::write(
            &file,
            "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n",
        )
        .unwrap();
        let registries = PackageRegistries {
            ca_file: Some(file.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let refused = save_settings(&state, registries).await.unwrap_err();
        assert!(refused.contains("private key"), "{refused}");
        assert!(settings(&state).is_empty());
        state.shutdown();
    }
}
