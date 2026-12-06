use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;
use tokio::net::TcpListener;

use super::*;
use crate::services::domain::grant::GrantAccess;

const SECRET: &str = "sk-very-secret-123";
const HEADER_SECRET: &str = "Bearer lin-secret-456";

async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

/// Mock npm and PyPI
async fn indexes() -> PackageIndexes {
    let router = Router::new()
        .route(
            "/npm/@acme/mcp/latest",
            get(|| async { Json(json!({"version": "1.4.2"})) }),
        )
        .route(
            "/npm/@acme/mcp",
            get(|| async {
                Json(json!({"versions": {"1.2.0": {}, "1.3.9": {}, "1.4.2": {}, "2.0.0": {}, "1.5.0-beta.1": {}}}))
            }),
        )
        .route(
            "/pypi/mcp-server-fetch/json",
            get(|| async { Json(json!({"info": {"version": "2025.4.7"}})) }),
        );
    let base = serve(router).await;
    PackageIndexes {
        npm: format!("{base}/npm"),
        pypi: format!("{base}/pypi"),
    }
}

/// Every file under `dir`, as text
fn all_text(dir: &Path) -> String {
    let mut out = String::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.push_str(&all_text(&path));
        } else if let Ok(text) = std::fs::read_to_string(&path) {
            out.push_str(&text);
        }
    }
    out
}

fn repo_text(state: &AppState) -> String {
    let root = state
        .store()
        .layout()
        .connectors_path()
        .parent()
        .unwrap()
        .to_path_buf();
    all_text(&root)
}

fn tool(name: &str, access: GrantAccess) -> PackageTool {
    PackageTool {
        name: name.into(),
        description: format!("{name} things"),
        access,
    }
}

#[tokio::test]
async fn versions_are_pinned_from_the_package_index_or_asked() {
    let indexes = indexes().await;
    let npx = PackageRunner::Npx;
    assert_eq!(
        indexes
            .resolve(npx, "@acme/mcp", &VersionWanted::Latest)
            .await
            .unwrap(),
        "1.4.2"
    );
    assert_eq!(
        indexes
            .resolve(npx, "@acme/mcp", &VersionWanted::Range("^1.2.0".into()))
            .await
            .unwrap(),
        "1.4.2",
        "the highest release in the range, never a pre-release or 2.x"
    );
    assert_eq!(
        indexes
            .resolve(npx, "@acme/mcp", &VersionWanted::Range("~1.3".into()))
            .await
            .unwrap(),
        "1.3.9"
    );
    assert_eq!(
        indexes
            .resolve(
                PackageRunner::Uvx,
                "mcp-server-fetch",
                &VersionWanted::Latest
            )
            .await
            .unwrap(),
        "2025.4.7"
    );
    let range = indexes
        .resolve(
            PackageRunner::Uvx,
            "mcp-server-fetch",
            &VersionWanted::Range(">=1".into()),
        )
        .await
        .unwrap_err();
    assert!(range.contains("exact version"), "{range}");
    assert!(indexes
        .resolve(npx, "@acme/missing", &VersionWanted::Latest)
        .await
        .is_err());
}

#[tokio::test]
async fn adding_a_server_writes_a_local_package_with_values_only_in_the_keyring() {
    let state = AppState::for_tests(vec![]);
    let home = tempfile::tempdir().unwrap();
    let input = McpServerInput {
        name: "Acme Tracker".into(),
        command: Some("npx -y @acme/mcp".into()),
        hosts: vec!["api.acme.example".into()],
        env: vec![SecretField {
            name: "ACME_API_KEY".into(),
            value: Some(SECRET.into()),
        }],
        tools: vec![tool("list_issues", GrantAccess::Read)],
        ..McpServerInput::default()
    };
    let info = add_with(&state, input, &indexes().await, home.path())
        .await
        .unwrap();
    assert_eq!(info.id, "acme-tracker");
    let package = info.package.as_ref().unwrap();
    assert!(package.local && package.registry.is_none());
    assert_eq!(
        package.runs, "npx -y @acme/mcp@1.4.2",
        "pinned before saving"
    );

    // The value is in the keyring; files hold only the entry's name
    assert_eq!(
        state
            .secrets()
            .get("nandi.connector.acme-tracker.env.acme_api_key")
            .unwrap()
            .as_deref(),
        Some(SECRET)
    );
    let files = repo_text(&state);
    assert!(files.contains("source: local"), "{files}");
    assert!(files.contains("nandi.connector.acme-tracker.env.acme_api_key"));
    assert!(!files.contains(SECRET), "no secret in any gold copy file");

    // Unconfirmed tools are write: they ask on every call
    let saved = state
        .store()
        .repos()
        .connectors
        .load_package("acme-tracker")
        .unwrap()
        .unwrap();
    assert_eq!(saved.tool_access("list_issues"), GrantAccess::Read);
    assert_eq!(saved.tool_access("delete_issue"), GrantAccess::Write);
    let decl = super::super::manifest(&state);
    let decl = decl.get("acme-tracker").unwrap();
    assert_eq!(
        super::super::catalog_config_list(decl, "safe_tools"),
        ["list_issues"]
    );
    // No grants: the first call asks through connector_access
    for access in [GrantAccess::Read, GrantAccess::Write] {
        assert!(!state.grants().allows(
            crate::services::builtin_agents::DEFAULT_AGENT,
            "acme-tracker",
            access
        ));
    }
    assert!(saved.check_public().is_err(), "never published");
    state.shutdown();
}

#[tokio::test]
async fn a_command_that_needs_this_computer_is_shown_and_never_added() {
    let state = AppState::for_tests(vec![]);
    let home = tempfile::tempdir().unwrap();
    let indexes = indexes().await;
    let input = McpServerInput {
        name: "Local app".into(),
        command: Some("node /Users/me/server.js".into()),
        ..McpServerInput::default()
    };
    let check = check_with(&state, input.clone(), &indexes, home.path())
        .await
        .unwrap();
    assert!(check.needs_this_computer.is_some());
    assert!(check.tools.is_empty() && check.error.is_none());
    let err = add_with(&state, input, &indexes, home.path())
        .await
        .unwrap_err();
    assert!(err.starts_with("Needs this computer"), "{err}");
    assert!(super::super::manifest(&state).get("local-app").is_none());

    let localhost = McpServerInput {
        name: "Dev server".into(),
        url: Some("http://localhost:3000/mcp".into()),
        ..McpServerInput::default()
    };
    let check = check_with(&state, localhost, &indexes, home.path())
        .await
        .unwrap();
    assert!(check.needs_this_computer.is_some());
    state.shutdown();
}

#[tokio::test]
async fn an_http_server_adds_its_host_and_keeps_headers_in_the_keyring() {
    let state = AppState::for_tests(vec![]);
    let home = tempfile::tempdir().unwrap();
    let input = McpServerInput {
        name: "Linear".into(),
        url: Some("https://mcp.linear.app/mcp".into()),
        headers: vec![SecretField {
            name: "Authorization".into(),
            value: Some(HEADER_SECRET.into()),
        }],
        ..McpServerInput::default()
    };
    let info = add_with(&state, input, &indexes().await, home.path())
        .await
        .unwrap();
    let package = info.package.unwrap();
    assert_eq!(package.hosts, ["mcp.linear.app"]);
    assert!(package.tools.is_empty(), "no tools yet: all ask");
    assert!(!repo_text(&state).contains("lin-secret"));
    assert_eq!(
        state
            .secrets()
            .get("nandi.connector.linear.header.authorization")
            .unwrap()
            .as_deref(),
        Some(HEADER_SECRET)
    );
    state.shutdown();
}

fn write_claude_settings(home: &Path) {
    std::fs::write(
        home.join(".claude.json"),
        json!({
            "mcpServers": {
                "tracker": {
                    "type": "stdio",
                    "command": "npx",
                    "args": ["-y", "@acme/mcp@1.2.0"],
                    "env": {"ACME_API_KEY": SECRET}
                },
                "linear": {"type": "http", "url": "https://mcp.linear.app/mcp",
                           "headers": {"Authorization": HEADER_SECRET}},
                "notes": {"command": "node", "args": ["/Users/me/notes/server.js"]}
            },
            "projects": {"/work/app": {"mcpServers": {
                "fetch": {"command": "uvx", "args": ["mcp-server-fetch"]}
            }}}
        })
        .to_string(),
    )
    .unwrap();
    let desktop = mcp_server::claude_desktop_config(home);
    std::fs::create_dir_all(desktop.parent().unwrap()).unwrap();
    std::fs::write(
        desktop,
        json!({"mcpServers": {"desk": {"command": "uvx", "args": ["desk-mcp==1.0"]}}}).to_string(),
    )
    .unwrap();
}

#[tokio::test]
async fn found_servers_stay_inactive_and_list_names_only() {
    let state = AppState::for_tests(vec![]);
    let home = tempfile::tempdir().unwrap();
    write_claude_settings(home.path());

    let found = find_imports_in(&state, home.path()).unwrap();
    assert!(found.offer, "offered on first open");
    let keys: Vec<&str> = found.servers.iter().map(|s| s.key.as_str()).collect();
    for key in [
        "claude-code/tracker",
        "claude-code/linear",
        "claude-code/notes",
        "claude-code-project:/work/app/fetch",
        "claude-desktop/desk",
    ] {
        assert!(keys.contains(&key), "{key} in {keys:?}");
    }
    let by = |key: &str| found.servers.iter().find(|s| s.key == key).unwrap();
    assert_eq!(by("claude-code/tracker").status, FoundStatus::NeedsReview);
    assert!(matches!(
        by("claude-code/notes").status,
        FoundStatus::NeedsThisComputer { .. }
    ));
    assert_eq!(by("claude-code/tracker").env_names, ["ACME_API_KEY"]);
    assert_eq!(
        by("claude-code/tracker").review.command.as_deref(),
        Some("npx -y @acme/mcp@1.2.0")
    );

    // Nothing in the list carries a value
    let listed = serde_json::to_string(&found).unwrap();
    assert!(
        !listed.contains(SECRET) && !listed.contains("lin-secret"),
        "{listed}"
    );
    // Nothing was installed, started or granted by finding them
    assert!(super::super::imported_keys(&state).is_empty());
    assert!(super::super::manifest(&state).get("tracker").is_none());
    assert!(state.grants().list().is_empty());
    assert!(!repo_text(&state).contains(SECRET));

    imports_offered(&state).unwrap();
    assert!(!find_imports_in(&state, home.path()).unwrap().offer);
    state.shutdown();
}

#[tokio::test]
async fn reviewing_a_found_server_moves_its_values_to_the_keyring() {
    let state = AppState::for_tests(vec![]);
    let home = tempfile::tempdir().unwrap();
    write_claude_settings(home.path());
    let found = find_imports_in(&state, home.path()).unwrap();
    let tracker = found
        .servers
        .iter()
        .find(|s| s.key == "claude-code/tracker")
        .unwrap();

    // The review is the add dialog, pre-filled with names only
    let mut review = tracker.review.clone();
    assert!(review.env.iter().all(|f| f.value.is_none()));
    review.tools = vec![tool("list_issues", GrantAccess::Read)];
    let info = add_with(&state, review, &indexes().await, home.path())
        .await
        .unwrap();
    assert_eq!(info.id, "tracker");
    assert_eq!(
        state
            .secrets()
            .get("nandi.connector.tracker.env.acme_api_key")
            .unwrap()
            .as_deref(),
        Some(SECRET),
        "the value came from the file straight to the keyring"
    );
    assert!(!repo_text(&state).contains(SECRET));
    assert_eq!(
        info.package.unwrap().imported_from.as_deref(),
        Some("claude-code/tracker")
    );
    assert!(state.grants().list().is_empty(), "reviewing grants nothing");

    let again = find_imports_in(&state, home.path()).unwrap();
    assert_eq!(
        again
            .servers
            .iter()
            .find(|s| s.key == "claude-code/tracker")
            .unwrap()
            .status,
        FoundStatus::Added {
            id: "tracker".into()
        }
    );

    // A server no longer in the file can't be reviewed
    let mut gone = tracker.review.clone();
    gone.import_key = Some("claude-code/vanished".into());
    gone.id = Some("vanished".into());
    assert!(add_with(&state, gone, &indexes().await, home.path())
        .await
        .is_err());
    state.shutdown();
}

#[tokio::test]
async fn mcp_json_in_a_shared_folder_is_found() {
    let state = AppState::for_tests(vec![]);
    let home = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    super::super::install_connector(&state, "filesystem")
        .await
        .unwrap();
    super::super::configure_connector(
        &state,
        "filesystem",
        super::super::folders::folders_config(&[super::super::folders::SharedFolder {
            id: "work".into(),
            path: shared.path().display().to_string(),
            access: super::super::folders::Access::Read,
        }]),
    )
    .await
    .unwrap();
    std::fs::write(
        shared.path().join(".mcp.json"),
        json!({"mcpServers": {"db": {"command": "uvx", "args": ["db-mcp==0.3.0"],
               "env": {"DB_URL": "postgres://user:pw@db"}}}})
        .to_string(),
    )
    .unwrap();
    let found = find_imports_in(&state, home.path()).unwrap();
    let db = found.servers.iter().find(|s| s.name == "db").unwrap();
    assert!(matches!(db.origin, ImportOrigin::McpJson { .. }));
    assert!(!serde_json::to_string(db).unwrap().contains("user:pw"));
    state.shutdown();
}

#[test]
fn a_failed_server_is_a_problem_with_a_fix() {
    let manifest = crate::services::domain::ConnectorManifest::from_yaml(
        "connectors:
  - id: tickets
    kind: mcp
    config:
      name: Tickets
      url: https://mcp.tickets.example/mcp
      package: {version: 0.1.0, source: local}
",
    )
    .unwrap();
    let decl = manifest.get("tickets").unwrap();
    let problems = crate::services::problems::Problems::new();
    problems.report(super::super::problem_report(
        decl,
        "Not signed in to 'tickets': Not signed in",
    ));
    let listed = problems.list();
    assert_eq!(listed[0].source, "connector:tickets");
    assert!(
        listed[0].message.contains("Sign in again"),
        "{}",
        listed[0].message
    );
    let problems = crate::services::problems::Problems::new();
    problems.report(super::super::problem_report(decl, "connection refused"));
    assert!(problems.list()[0].message.contains("Check it again"));
}
