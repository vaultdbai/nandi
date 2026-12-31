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
        super::company_ca::check_settings_file(path)?;
    }
    for (label, upstream) in [("pip", &registries.pip), ("npm", &registries.npm)] {
        let Some(upstream) = upstream else {
            continue;
        };
        let url = Url::parse(&upstream.url).map_err(|e| format!("The {label} URL: {e}"))?;
        if let Some(refusal) = public_registry_refusal(label, &url) {
            return Err(refusal);
        }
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

/// The Lock box entry "Move to Lock box" made, by name. Never the token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MovedToLockBox {
    pub entry: String,
}

/// Moves the login this computer's own config holds for the pip or npm
/// registry into the Lock box ("Move to Lock box" in Settings): a new entry
/// bound to the registry's host and open to Package registries, which
/// Settings' override then names. The host file is never edited. The token is
/// read here on the host and goes only into the entry: the caller names the
/// registry, never the token.
pub async fn move_to_lock_box(
    state: &AppState,
    kind: RegistryKind,
) -> Result<MovedToLockBox, String> {
    move_to_lock_box_from(state, kind, &super::host_registries::DETECTOR.detect()).await
}

/// [`move_to_lock_box`] for what `found` holds
pub(crate) async fn move_to_lock_box_from(
    state: &AppState,
    kind: RegistryKind,
    found: &crate::services::domain::host_registries::HostRegistries,
) -> Result<MovedToLockBox, String> {
    use crate::services::domain::host_registries::HostSecret;
    use crate::services::domain::lock_box::{
        EntryKind, KeyAuth, KeyHeader, KeyRules, LockLevel, REGISTRIES_AGENT,
    };
    use crate::services::lock_box::entries::{add_entry, delete_entry, NewEntry};

    let mut registries = settings(state);
    let (label, upstream, set) = match kind {
        RegistryKind::Pip => ("pip", found.pip.as_ref(), &mut registries.pip),
        RegistryKind::Npm => ("npm", found.npm.as_ref(), &mut registries.npm),
        RegistryKind::Docker => {
            return Err(
                "Docker uses your own `docker login`. There is no token for Nandi to move."
                    .to_string(),
            )
        }
    };
    if set.is_some() {
        return Err(format!(
            "The {label} registry is set in Settings already. Change its Lock box entry there."
        ));
    }
    let upstream = upstream
        .ok_or_else(|| format!("No {label} registry was found on this computer's config."))?;
    let credential = upstream.credential.as_ref().ok_or_else(|| {
        format!(
            "The {label} registry on this computer holds no token, so there is nothing to move."
        )
    })?;
    let url = Url::parse(&upstream.url).map_err(|e| format!("The {label} URL: {e}"))?;
    let host = url
        .host_str()
        .filter(|_| url.scheme() == "https" && url.port().is_none())
        .ok_or_else(|| {
            format!(
                "The Lock box serves registries over https on the default port only. Ask IT for an https address for {}.",
                upstream.url
            )
        })?
        .to_ascii_lowercase();

    let mut rules = KeyRules::plain(match credential.secret {
        HostSecret::Token(_) => EntryKind::Token,
        HostSecret::Basic { .. } => EntryKind::Login,
    });
    rules.hosts = vec![host.clone()];
    rules.agents = vec![REGISTRIES_AGENT.to_string()];
    // A package download has no task to ask in
    rules.lock = LockLevel::Open;
    let (value, username) = match &credential.secret {
        HostSecret::Token(token) => {
            rules.header = Some(KeyHeader {
                name: "authorization".to_string(),
                prefix: "Bearer ".to_string(),
            });
            (token.clone(), None)
        }
        HostSecret::Basic { user, password } => {
            rules.auth = KeyAuth::Basic;
            (password.clone(), Some(user.clone()))
        }
    };
    let base = format!("{label}-{host}");
    let mut moved = None;
    for number in 1..=9 {
        let name = if number == 1 {
            base.clone()
        } else {
            format!("{base}-{number}")
        };
        let new = NewEntry {
            kind: rules.kind,
            name: Some(name.clone()),
            title: Some(format!("{label} registry {host}")),
            username: username.clone(),
            value: value.clone(),
            url: username.is_some().then(|| upstream.url.clone()),
            notes: Some(format!("Moved from {} by Nandi", credential.source)),
            rules: rules.clone(),
        };
        match add_entry(state, new).await {
            Ok(id) => {
                moved = Some((name, id));
                break;
            }
            // Taken: try the next name
            Err(e) if e.starts_with("There is already an entry named") => {}
            Err(e) => return Err(e),
        }
    }
    let (name, id) = moved.ok_or_else(|| {
        format!("The Lock box already holds entries named {base}. Rename one, then try again.")
    })?;

    *set = Some(crate::services::domain::settings::RegistryUpstream {
        url: upstream.url.clone(),
        entry: name.clone(),
    });
    if let Err(e) = save_settings(state, registries).await {
        // No half-done move: the entry goes, the host file was never touched
        let _ = delete_entry(state, id).await;
        return Err(e);
    }
    Ok(MovedToLockBox { entry: name })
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
    let upstream = match kind {
        RegistryKind::Pip => registries.pip.as_ref(),
        _ => registries.npm.as_ref(),
    };
    let on_401 = match upstream {
        Some(upstream) => {
            let public = Url::parse(&upstream.url)
                .ok()
                .and_then(|url| public_registry_refusal(label, &url));
            match public {
                Some(refusal) => refusal,
                None => {
                    let form = crate::services::lock_box::registry_entry_form(state, &upstream.entry).await;
                    refused_entry_message(label, &upstream.entry, form.as_deref())
                }
            }
        }
        None => refused_entry_message(label, "", None),
    };
    Ok(test_through_proxy(label, host, path, &on_401).await)
}

/// Hosts that are the public registries, never a company's
const PUBLIC_REGISTRY_HOSTS: [&str; 4] = [
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "pypi.org",
    "files.pythonhosted.org",
];

/// Why a public registry's URL can't be the company's (a company credential
/// must never go to one). `None` for any other host.
fn public_registry_refusal(label: &str, url: &Url) -> Option<String> {
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    if !PUBLIC_REGISTRY_HOSTS.contains(&host.as_str()) {
        return None;
    }
    let example = if label == "npm" {
        "https://<company>.jfrog.io/artifactory/api/npm/<repo>/"
    } else {
        "https://<company>.jfrog.io/artifactory/api/pypi/<repo>/simple"
    };
    Some(format!(
        "That's the public {label} registry, not your company's. Put your company's {label} URL here (Artifactory: {example}), or leave {label} empty to use public {label} with no credentials."
    ))
}

/// What a 401 from the registry says about the entry: how it was sent, and
/// the usual fix. `form` is [`lock_box::registry_entry_form`].
fn refused_entry_message(label: &str, entry: &str, form: Option<&str>) -> String {
    let named = if entry.is_empty() {
        "the Lock box entry".to_string()
    } else {
        format!("the Lock box entry '{entry}'")
    };
    match form {
        Some("HTTP basic") => format!(
            "The {label} registry refused {named} (sent as HTTP basic). Check the username and that the password is an API token the registry accepts."
        ),
        Some(form) => format!(
            "The {label} registry refused {named} (sent as {form}). Artifactory and Nexus usually want an HTTP basic login: your username and an API token. A value from .npmrc `_auth=` is already base64 of user:password: add the user and password as a basic login instead."
        ),
        None => format!("The {label} registry refused {named}. Check the entry's token."),
    }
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
async fn test_through_proxy(label: &str, host: &str, path: &str, on_401: &str) -> RegistryTest {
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
            registry_reply(label, status, &body, on_401)
        }
        Err(e) => RegistryTest::failed(format!("The test failed: {}", e.without_url())),
    }
}

/// What the proxy's answer to the test fetch says. The proxy puts its
/// reasons in `{"error": ...}` (a Lock box entry that asks each time, a
/// locked box, a redirect to another host).
fn registry_reply(label: &str, status: u16, body: &str, on_401: &str) -> RegistryTest {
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
        401 => RegistryTest::failed(on_401),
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
            "",
        );
        assert!(
            !reply.ok && reply.message.contains("Lock box is locked"),
            "{reply:?}"
        );
        assert!(registry_reply("pip", 200, "<html>", "").ok);
        let refused = refused_entry_message("pip", "corp-pip", None);
        assert!(registry_reply("pip", 401, "", &refused)
            .message
            .contains("refused the Lock box entry 'corp-pip'"));
    }

    #[test]
    fn a_refused_entry_says_how_it_was_sent_and_the_usual_fix() {
        let bearer = refused_entry_message("npm", "corp-npm", Some("Authorization: Bearer"));
        assert!(bearer.contains("'corp-npm' (sent as Authorization: Bearer)"), "{bearer}");
        assert!(bearer.contains("HTTP basic login") && bearer.contains("_auth="));
        let basic = refused_entry_message("npm", "corp-npm", Some("HTTP basic"));
        assert!(basic.contains("(sent as HTTP basic)") && basic.contains("API token"));
        assert!(!basic.contains("_auth="));
    }

    #[test]
    fn a_public_registry_is_refused_as_the_company_s() {
        let url = |u: &str| Url::parse(u).unwrap();
        let npm = public_registry_refusal("npm", &url("https://registry.npmjs.org/")).unwrap();
        assert!(npm.contains("public npm registry") && npm.contains("api/npm/<repo>/"));
        assert!(public_registry_refusal("pip", &url("https://pypi.org/simple")).unwrap().contains("api/pypi/"));
        assert!(public_registry_refusal("pip", &url("https://FILES.pythonhosted.org/")).is_some());
        assert!(public_registry_refusal("npm", &url("https://registry.yarnpkg.com/")).is_some());
        assert!(public_registry_refusal("npm", &url("https://acme.jfrog.io/artifactory/api/npm/npm/")).is_none());
    }

    // --- Move to Lock box ---

    use crate::services::domain::host_registries::{
        HostCredential, HostRegistries, HostSecret, HostUpstream,
    };
    use crate::services::lock_box::tests::{open_the_box, state_with_agent};

    const HOST_TOKEN: &str = "npm-token-from-the-file-0123456789";

    fn host_with(secret: Option<HostSecret>, url: &str) -> HostRegistries {
        let upstream = HostUpstream {
            url: url.to_string(),
            credential: secret.map(|secret| HostCredential {
                secret,
                source: "~/.npmrc".to_string(),
                always_auth: false,
            }),
            source: "~/.npmrc".to_string(),
        };
        HostRegistries {
            npm: Some(upstream.clone()),
            pip: Some(upstream),
            ..Default::default()
        }
    }

    async fn entries(state: &AppState) -> Vec<crate::services::lock_box::entries::EntryView> {
        crate::services::lock_box::entries::list(state)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_host_token_moves_into_a_lock_box_entry_the_proxy_can_use() {
        use crate::services::domain::lock_box::{EntryKind, LockLevel, REGISTRIES_AGENT};
        let state = state_with_agent();
        open_the_box(&state).await;
        let url = "https://artifactory.example.com/api/npm/npm/";
        let found = host_with(Some(HostSecret::Token(HOST_TOKEN.to_string())), url);

        let moved = move_to_lock_box_from(&state, RegistryKind::Npm, &found)
            .await
            .unwrap();
        assert_eq!(moved.entry, "npm-artifactory.example.com");
        // Nothing about the token goes back to the screen
        let shown = serde_json::to_string(&moved).unwrap();
        assert!(!shown.contains(HOST_TOKEN), "{shown}");

        // Settings now names the entry, for npm only
        let set = settings(&state);
        let npm = set.npm.unwrap();
        assert_eq!(npm.url, url);
        assert_eq!(npm.entry, moved.entry);
        assert!(set.pip.is_none());

        // The entry is bound to the registry's host, for the registries only,
        // and never asks (a download has no task to ask in)
        let all = entries(&state).await;
        let entry = all
            .iter()
            .find(|e| e.name.as_deref() == Some("npm-artifactory.example.com"))
            .unwrap();
        assert_eq!(entry.kind, EntryKind::Token);
        assert_eq!(entry.rules.hosts, vec!["artifactory.example.com"]);
        assert_eq!(entry.rules.agents, vec![REGISTRIES_AGENT]);
        assert_eq!(entry.rules.lock, LockLevel::Open);

        // The proxy's release gets the token from the box
        let released = crate::services::lock_box::release_for_registry(
            &state,
            "writer",
            &moved.entry,
            &Url::parse(url).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(released.header_value, format!("Bearer {HOST_TOKEN}"));
        state.shutdown();
    }

    #[tokio::test]
    async fn a_host_login_moves_as_an_http_basic_login() {
        use crate::services::domain::lock_box::{EntryKind, KeyAuth};
        let state = state_with_agent();
        open_the_box(&state).await;
        let url = "https://artifactory.example.com/api/pypi/pypi/simple";
        let secret = HostSecret::Basic {
            user: "alice".to_string(),
            password: "s3cret-password-9f2".to_string(),
        };
        let found = host_with(Some(secret), url);

        let moved = move_to_lock_box_from(&state, RegistryKind::Pip, &found)
            .await
            .unwrap();
        assert_eq!(moved.entry, "pip-artifactory.example.com");
        assert_eq!(settings(&state).pip.unwrap().entry, moved.entry);
        let all = entries(&state).await;
        let entry = all
            .iter()
            .find(|e| e.name.as_deref() == Some(moved.entry.as_str()))
            .unwrap();
        assert_eq!(entry.kind, EntryKind::Login);
        assert_eq!(entry.rules.auth, KeyAuth::Basic);
        let released = crate::services::lock_box::release_for_registry(
            &state,
            "writer",
            &moved.entry,
            &Url::parse(url).unwrap(),
        )
        .await
        .unwrap();
        assert!(released.header_value.starts_with("Basic "));
        state.shutdown();
    }

    #[tokio::test]
    async fn a_taken_name_gets_the_next_one() {
        let state = state_with_agent();
        open_the_box(&state).await;
        let url = "https://artifactory.example.com/api/npm/npm/";
        let found = host_with(Some(HostSecret::Token(HOST_TOKEN.to_string())), url);
        let first = move_to_lock_box_from(&state, RegistryKind::Npm, &found)
            .await
            .unwrap();
        // Settings' override is cleared, as if the person removed it
        save_settings(&state, PackageRegistries::default())
            .await
            .unwrap();
        let second = move_to_lock_box_from(&state, RegistryKind::Npm, &found)
            .await
            .unwrap();
        assert_eq!(first.entry, "npm-artifactory.example.com");
        assert_eq!(second.entry, "npm-artifactory.example.com-2");
        state.shutdown();
    }

    #[tokio::test]
    async fn a_move_that_cannot_happen_says_why_and_changes_nothing() {
        let state = state_with_agent();
        let url = "https://artifactory.example.com/api/npm/npm/";
        let token = || Some(HostSecret::Token(HOST_TOKEN.to_string()));

        // A box that isn't set up takes no entry, and nothing is saved
        let found = host_with(token(), url);
        let locked = move_to_lock_box_from(&state, RegistryKind::Npm, &found)
            .await
            .unwrap_err();
        assert!(!locked.is_empty());
        assert!(settings(&state).is_empty());
        assert!(entries(&state).await.is_empty());

        open_the_box(&state).await;
        // Docker has no token to move
        let docker = move_to_lock_box_from(&state, RegistryKind::Docker, &found)
            .await
            .unwrap_err();
        assert!(docker.contains("docker login"), "{docker}");
        // No login in the file
        let bare = host_with(None, url);
        let none = move_to_lock_box_from(&state, RegistryKind::Npm, &bare)
            .await
            .unwrap_err();
        assert!(none.contains("no token"), "{none}");
        // Nothing found at all
        let nothing = move_to_lock_box_from(&state, RegistryKind::Npm, &HostRegistries::default())
            .await
            .unwrap_err();
        assert!(nothing.contains("No npm registry"), "{nothing}");
        // The Lock box serves https on the default port only
        for bad in [
            "http://artifactory.example.com/npm/",
            "https://artifactory.example.com:8443/npm/",
        ] {
            let found = host_with(token(), bad);
            let refused = move_to_lock_box_from(&state, RegistryKind::Npm, &found)
                .await
                .unwrap_err();
            assert!(refused.contains("https"), "{bad}: {refused}");
        }
        assert!(settings(&state).is_empty());
        assert!(entries(&state).await.is_empty());

        // Settings names a registry already: the person changes it there
        move_to_lock_box_from(&state, RegistryKind::Npm, &found)
            .await
            .unwrap();
        let again = move_to_lock_box_from(&state, RegistryKind::Npm, &found)
            .await
            .unwrap_err();
        assert!(again.contains("set in Settings already"), "{again}");
        assert_eq!(entries(&state).await.len(), 1);
        state.shutdown();
    }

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
        assert!(refused.contains("isn't a certificate file"), "{refused}");
        assert!(settings(&state).is_empty());
        state.shutdown();
    }

    #[tokio::test]
    async fn a_refused_ca_file_says_nothing_of_its_contents() {
        let state = state_with_agent();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-ca.pem");
        std::fs::write(
            &file,
            "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----\n\
             -----BEGIN SECRET NOTE-----\nAAAA\n-----END SECRET NOTE-----\n",
        )
        .unwrap();
        let path = |p: &std::path::Path| PackageRegistries {
            ca_file: Some(p.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let refused = save_settings(&state, path(&file)).await.unwrap_err();
        for leaked in ["OPENSSH", "SECRET", "NOTE", "private key", "block"] {
            assert!(!refused.contains(leaked), "{leaked}: {refused}");
        }
        // A file that isn't there, or isn't a file: only "couldn't read"
        for unreadable in [dir.path().join("none.pem"), dir.path().to_path_buf()] {
            let refused = save_settings(&state, path(&unreadable)).await.unwrap_err();
            assert!(refused.contains("couldn't read"), "{refused}");
        }
        assert!(settings(&state).is_empty());
        state.shutdown();
    }
}
