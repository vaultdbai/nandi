use std::path::PathBuf;

use serde_json::json;

use super::*;

fn words(line: &str) -> (String, Vec<String>) {
    let mut w = split_command_line(line).unwrap();
    let command = w.remove(0);
    (command, w)
}

fn plan(line: &str) -> Result<CommandPlan, String> {
    let (command, args) = words(line);
    plan_command(&command, &args)
}

#[test]
fn command_lines_split_and_join_with_quotes() {
    assert_eq!(
        split_command_line(r#"npx -y "@a/b@1.0.0" 'two words'"#).unwrap(),
        ["npx", "-y", "@a/b@1.0.0", "two words"]
    );
    assert!(split_command_line("npx \"open").is_err());
    let joined = join_command_line(&["uvx".into(), "a==1".into(), "two words".into()]);
    assert_eq!(joined, "uvx a==1 \"two words\"");
}

#[test]
fn npx_and_uvx_say_which_version_they_want() {
    assert_eq!(
        plan("npx -y @acme/mcp@1.2.3 --flag").unwrap(),
        CommandPlan::Package {
            runner: PackageRunner::Npx,
            package: "@acme/mcp".into(),
            version: VersionWanted::Exact("1.2.3".into()),
            args: vec!["--flag".into()],
        }
    );
    let latest = |line: &str| match plan(line).unwrap() {
        CommandPlan::Package { version, .. } => version,
        other => panic!("{other:?}"),
    };
    assert_eq!(latest("npx -y @acme/mcp"), VersionWanted::Latest);
    assert_eq!(latest("npx @acme/mcp@latest"), VersionWanted::Latest);
    assert_eq!(
        latest("npx -y @acme/mcp@^1.2.0"),
        VersionWanted::Range("^1.2.0".into())
    );
    assert_eq!(
        latest("npx -y @acme/mcp@1.2"),
        VersionWanted::Range("1.2".into())
    );
    assert_eq!(latest("uvx mcp-server-fetch"), VersionWanted::Latest);
    assert_eq!(
        latest("uvx mcp-server-fetch==2025.4.7"),
        VersionWanted::Exact("2025.4.7".into())
    );
    assert_eq!(
        latest("uvx mcp-server-fetch>=1.0"),
        VersionWanted::Range(">=1.0".into())
    );
    // A Windows shim path is still npx
    assert!(matches!(
        plan(r"C:\nodejs\npx.cmd -y pkg@1.0.0").unwrap(),
        CommandPlan::Package { .. }
    ));
    assert!(plan("npx --package=x y").is_err());
}

#[test]
fn a_command_that_needs_this_computer_is_never_a_package() {
    for line in [
        "node /Users/me/server.js",
        "python server.py",
        "/Applications/Thing.app/Contents/MacOS/thing --mcp",
        "npx -y @modelcontextprotocol/server-filesystem /Users/me/Documents",
        r"npx -y @modelcontextprotocol/server-filesystem C:\Users\me",
        "uvx tool --root=~/notes",
        "docker run -i --rm -v /Users/me:/data mcp/fs:1.0.0",
        "docker run --network host mcp/fs:1.0.0",
    ] {
        assert!(
            matches!(plan(line).unwrap(), CommandPlan::NeedsThisComputer { .. }),
            "{line}"
        );
    }
}

#[test]
fn docker_run_keeps_the_image_and_env_names_and_wants_a_pinned_tag() {
    assert_eq!(
        plan("docker run -i --rm -e GITHUB_TOKEN -e MODE=fast ghcr.io/github/github-mcp-server:v0.5.0 stdio")
            .unwrap(),
        CommandPlan::Image {
            image: "ghcr.io/github/github-mcp-server:v0.5.0".into(),
            args: vec!["stdio".into()],
            env: vec![
                ("GITHUB_TOKEN".into(), None),
                ("MODE".into(), Some("fast".into())),
            ],
        }
    );
    assert!(plan("docker run -i mcp/fetch").is_err(), "no tag");
    assert!(plan("docker run -i mcp/fetch:latest").is_err());
    assert!(plan("docker run --privileged mcp/fetch:1.0").is_err());
    assert!(plan("docker run -i mcp/fetch@sha256:abc").is_ok());
    assert!(plan("docker exec x").is_err());
}

#[test]
fn urls_on_this_computer_need_this_computer() {
    assert!(plan_url("https://mcp.linear.app/mcp").unwrap().is_none());
    assert!(plan_url("http://localhost:3000/mcp").unwrap().is_some());
    assert!(plan_url("http://127.0.0.1:8080").unwrap().is_some());
    assert!(plan_url("http://mcp.example.com").is_err(), "https only");
    assert!(plan_url("http://[::ffff:127.0.0.1]/mcp").unwrap().is_some());
    assert_eq!(
        url_host("https://Mcp.Example.com:8443/x").unwrap(),
        "mcp.example.com:8443"
    );
}

#[test]
fn a_company_server_on_a_private_network_may_be_saved() {
    for url in [
        "https://10.0.0.5/mcp",
        "https://192.168.1.1/mcp",
        "https://172.16.0.1/mcp",
        "https://100.64.0.1/mcp",
        "https://[fd00::1]/mcp",
        "https://[::ffff:10.0.0.5]/mcp",
        "https://mcp.corp/mcp",
        "https://93.184.216.34/mcp",
    ] {
        assert!(plan_url(url).unwrap().is_none(), "{url}");
    }
    assert!(plan_url("http://10.0.0.5/mcp").is_err(), "https only");
}

#[test]
fn cloud_metadata_and_reserved_addresses_are_refused_when_saved() {
    for url in [
        "https://169.254.169.254/latest/meta-data",
        "https://[fe80::1]/mcp",
        "https://[::ffff:169.254.169.254]/mcp",
        "https://224.0.0.1/mcp",
        "https://255.255.255.255/mcp",
    ] {
        let err = plan_url(url).unwrap_err();
        assert!(err.contains("cloud metadata or reserved"), "{url}: {err}");
    }
}

#[test]
fn ids_and_keyring_entries_are_lowercase() {
    assert_eq!(slug("GitHub (work)"), "github-work");
    assert_eq!(slug("  "), "mcp-server");
    assert_eq!(
        secret_entry("linear", &SecretSlot::Env("LINEAR_API_KEY".into())),
        "nandi.connector.linear.env.linear_api_key"
    );
    assert_eq!(
        secret_entry("linear", &SecretSlot::Header("X-Api Key".into())),
        "nandi.connector.linear.header.x-api-key"
    );
    for entry in [
        secret_entry("a", &SecretSlot::Env("A".into())),
        secret_entry("a", &SecretSlot::Header("Authorization".into())),
    ] {
        crate::services::domain::settings::SecretRef::parse(entry).unwrap();
    }
}

#[test]
fn claude_json_has_user_and_project_servers_and_keeps_values_out_of_debug() {
    let path = PathBuf::from("/home/me/.claude.json");
    let json = json!({
        "mcpServers": {
            "github": {
                "type": "stdio",
                "command": "npx",
                "args": ["-y", "@modelcontextprotocol/server-github"],
                "env": {"GITHUB_PERSONAL_ACCESS_TOKEN": "ghp_secret"}
            },
            "linear": {"type": "http", "url": "https://mcp.linear.app/mcp",
                       "headers": {"Authorization": "Bearer lin_secret"}},
            "broken": {"type": "stdio"}
        },
        "projects": {
            "/home/me/app": {"mcpServers": {
                "db": {"command": "uvx", "args": ["db-mcp"], "env": {"DB_URL": "${DATABASE_URL}"}}
            }}
        }
    });
    let found = parse_claude_json(&json, &path);
    assert_eq!(
        found.len(),
        3,
        "the server with no command or url is skipped"
    );
    let github = found.iter().find(|f| f.name == "github").unwrap();
    assert_eq!(github.origin, ImportOrigin::ClaudeCode);
    assert_eq!(github.key(), "claude-code/github");
    assert_eq!(github.env_names(), ["GITHUB_PERSONAL_ACCESS_TOKEN"]);
    let linear = found.iter().find(|f| f.name == "linear").unwrap();
    assert_eq!(
        linear.transport,
        FoundTransport::Http {
            url: "https://mcp.linear.app/mcp".into()
        }
    );
    assert_eq!(linear.header_names(), ["Authorization"]);
    let debug = format!("{found:?}");
    assert!(
        !debug.contains("ghp_secret") && !debug.contains("lin_secret"),
        "{debug}"
    );
    let db = found.iter().find(|f| f.name == "db").unwrap();
    assert_eq!(
        db.origin,
        ImportOrigin::ClaudeCodeProject {
            folder: "/home/me/app".into()
        }
    );
    let db = db
        .clone()
        .expand_env(|var| (var == "DATABASE_URL").then(|| "postgres://x".to_string()));
    assert_eq!(db.secrets()[0].1, "postgres://x");
    let unknown = found[0].clone().expand_env(|_| None);
    assert!(!unknown.secrets().is_empty());
}

#[test]
fn tool_descriptions_fit_the_file() {
    assert_eq!(tool_description("x", "  "), "x");
    assert_eq!(tool_description("x", &"a".repeat(300)).len(), 200);
}
