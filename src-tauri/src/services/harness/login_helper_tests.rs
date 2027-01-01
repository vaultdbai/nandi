use std::ffi::OsString;
use std::time::{Duration, Instant};

use super::*;
use crate::services::domain::login_helper::{LoginValues, DEFAULT_TIMEOUT_SECS};
use crate::services::harness::aws_auth::CredentialSource;

fn helper() -> LoginHelper {
    LoginHelper {
        name: "AWS login".into(),
        program: "aws".into(),
        args: vec![
            "sso".into(),
            "login".into(),
            "--profile".into(),
            "{profile}".into(),
        ],
        profile: "dev".into(),
        visible: false,
        timeout_secs: DEFAULT_TIMEOUT_SECS,
        values: LoginValues::default(),
    }
}

fn host_path() -> Option<OsString> {
    std::env::var_os("PATH")
}

/// A shell, only to give the tests a program that behaves a known way
fn shell(script: &str, env: Vec<(OsString, OsString)>, timeout: Duration) -> Launch {
    let (program, flag) = if cfg!(windows) {
        ("cmd", "/c")
    } else {
        ("sh", "-c")
    };
    Launch {
        program: resolve_program(program, host_path().as_deref()).unwrap(),
        args: vec![flag.into(), script.into()],
        env,
        visible: false,
        timeout,
    }
}

fn test_env() -> Vec<(OsString, OsString)> {
    login_env(std::env::vars_os(), "dev")
}

fn status(valid: bool, account: Option<&str>, error: Option<&str>) -> CredentialStatus {
    CredentialStatus {
        source: CredentialSource::Sso,
        valid,
        profile: Some("dev".into()),
        region: Some("us-east-1".into()),
        account_id: account.map(str::to_string),
        arn: account.map(|a| format!("arn:aws:sts::{a}:assumed-role/dev/ada")),
        expires_at: None,
        expired: false,
        error: error.map(str::to_string),
        checked_at: 0.0,
    }
}

#[test]
fn the_environment_keeps_only_what_a_login_tool_needs() {
    let host: Vec<(OsString, OsString)> = [
        ("PATH", "/bin"),
        ("HOME", "/home/ada"),
        ("TEMP", "/tmp"),
        ("https_proxy", "http://proxy.example.com:8080"),
        ("SSL_CERT_FILE", "/etc/company-ca.pem"),
        ("AWS_CONFIG_FILE", "/home/ada/.aws/config"),
        ("AWS_PROFILE", "someone-else"),
        ("GITHUB_TOKEN", "shh"),
        ("AWS_SECRET_ACCESS_KEY", "shh"),
        ("ANTHROPIC_API_KEY", "shh"),
        ("NANDI_RELAY_SECRET", "shh"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect();
    let env = login_env(host, "dev");
    let names: Vec<String> = env
        .iter()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        [
            "PATH",
            "HOME",
            "TEMP",
            "https_proxy",
            "SSL_CERT_FILE",
            "AWS_CONFIG_FILE",
            "AWS_PROFILE"
        ]
    );
    assert_eq!(env.last().unwrap().1, OsString::from("dev"));
    assert!(!env.iter().any(|(_, v)| v == "shh" || v == "someone-else"));
}

#[tokio::test]
async fn the_helper_sees_only_the_cleared_environment() {
    let (script, expected) = if cfg!(windows) {
        (
            "echo %AWS_PROFILE%^|%CARGO_PKG_NAME%",
            "dev|%CARGO_PKG_NAME%",
        )
    } else {
        (
            "echo \"$AWS_PROFILE|${CARGO_PKG_NAME:-unset}\"",
            "dev|unset",
        )
    };
    assert!(
        std::env::var_os("CARGO_PKG_NAME").is_some(),
        "cargo sets it"
    );
    let ran = run(&shell(script, test_env(), Duration::from_secs(20))).await;
    assert_eq!(ran.exit, Exit::Code(0), "{}", ran.tail);
    assert_eq!(ran.tail.trim(), expected);
}

#[tokio::test]
async fn exit_codes_and_missing_programs_come_back() {
    let ran = run(&shell("exit 3", test_env(), Duration::from_secs(20))).await;
    assert_eq!(ran.exit, Exit::Code(3));

    let mut missing = shell("exit 0", test_env(), Duration::from_secs(5));
    missing.program = std::env::temp_dir().join("nandi-no-such-login-tool.exe");
    assert!(matches!(run(&missing).await.exit, Exit::NotStarted(_)));
}

#[tokio::test]
async fn the_timeout_kills_the_whole_tree() {
    // The shell starts a child that holds the output pipe: unless the
    // child dies too, the run waits out the pipe grace period
    let script = if cfg!(windows) {
        "ping -n 30 127.0.0.1"
    } else {
        "sleep 30 & sleep 30"
    };
    let started = Instant::now();
    let ran = run(&shell(script, test_env(), Duration::from_millis(800))).await;
    assert_eq!(ran.exit, Exit::TimedOut);
    assert!(
        started.elapsed() < Duration::from_millis(2_600),
        "took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn output_is_scrubbed_before_it_is_kept() {
    let ran = run(&shell(
        "echo aws_secret_access_key=wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY && echo AKIAABCDEFGHIJKLMNOP",
        test_env(),
        Duration::from_secs(20),
    ))
    .await;
    assert_eq!(ran.exit, Exit::Code(0));
    assert!(!ran.tail.contains("wJalrXUtnFEMI"), "{}", ran.tail);
    assert!(!ran.tail.contains("AKIAABCDEFGHIJKLMNOP"), "{}", ran.tail);
    assert!(ran.tail.contains("[redacted]"), "{}", ran.tail);
}

#[test]
fn programs_resolve_but_never_to_a_batch_file() {
    let dir = tempfile::tempdir().unwrap();
    let batch = dir.path().join("login.cmd");
    std::fs::write(&batch, "@echo off").unwrap();
    let err = resolve_program(batch.to_str().unwrap(), None).unwrap_err();
    assert!(err.contains("batch file"), "{err}");

    // Windows ignores trailing dots and spaces: still a batch file
    let dotted = format!("{}. .", batch.display());
    assert!(resolve_program(&dotted, None).is_err());

    let missing = dir.path().join("nope.exe");
    assert!(resolve_program(missing.to_str().unwrap(), None).is_err());
    assert!(resolve_program("nandi-no-such-tool", Some(dir.path().as_os_str())).is_err());
}

/// A program named `tool` in `dir` that PATH lookups find
fn fake_tool(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join(if cfg!(windows) { "tool.exe" } else { "tool" });
    std::fs::write(&path, "not really a program").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

fn path_env(dir: &std::path::Path) -> Vec<(OsString, OsString)> {
    vec![("PATH".into(), dir.as_os_str().to_owned())]
}

#[test]
fn prepare_resolves_the_program_and_fills_the_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let tool = fake_tool(dir.path());
    let mut h = helper();
    h.program = "tool".into();
    let prepared = prepare(h, path_env(dir.path())).unwrap();
    assert_eq!(prepared.program, tool);
    assert_eq!(prepared.args, ["sso", "login", "--profile", "dev"]);
    let text = approval_text(&prepared);
    assert!(text.contains(&tool.display().to_string()), "{text}");
    assert!(text.contains("  --profile\n  dev"), "{text}");
}

#[test]
fn a_definition_runs_only_under_its_approved_hash() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    fake_tool(dir.path());
    fake_tool(other.path());
    let mut h = helper();
    h.program = "tool".into();
    let approved = prepare(h.clone(), path_env(dir.path())).unwrap().hash;
    assert!(check_approval(&approved, Some(&approved)).is_ok());

    let mut edited = h.clone();
    edited.args.push("--and-more".into());
    let edited = prepare(edited, path_env(dir.path())).unwrap().hash;
    let err = check_approval(&edited, Some(&approved)).unwrap_err();
    assert!(err.contains("changed since you approved it"), "{err}");

    // The same definition finds a different program on PATH: asks again
    let moved = prepare(h, path_env(other.path())).unwrap().hash;
    assert!(check_approval(&moved, Some(&approved)).is_err());

    assert!(check_approval(&approved, None)
        .unwrap_err()
        .contains("isn't approved"));
}

#[test]
fn approval_lives_in_the_keyring() {
    let dir = tempfile::tempdir().unwrap();
    fake_tool(dir.path());
    let mut h = helper();
    h.program = "tool".into();
    let prepared = prepare(h, path_env(dir.path())).unwrap();
    let secrets = Secrets::in_memory();
    assert!(!is_approved(&secrets, &prepared));
    secrets.set(APPROVED_ENTRY, &prepared.hash).unwrap();
    assert!(is_approved(&secrets, &prepared));
}

#[test]
fn results_map_to_plain_words() {
    let ok = status(true, Some("123456789012"), None);
    let (outcome_ok, account, arn, error) = outcome(&Exit::Code(0), 300, "dev", Some(&ok));
    assert_eq!(outcome_ok, LoginHelperOutcome::Ok);
    assert_eq!(account.as_deref(), Some("123456789012"));
    assert!(arn.unwrap().starts_with("arn:aws:sts::123456789012"));
    assert!(error.is_none());

    let cases = [
        (Exit::Code(2), None, "exited with code 2"),
        (Exit::TimedOut, None, "within 300 seconds"),
        (Exit::Stopped, None, "stopped before it finished"),
        (
            Exit::NotStarted("Could not start x".into()),
            None,
            "Could not start x",
        ),
        (
            Exit::Code(0),
            Some(status(false, None, Some("The sign-in has expired"))),
            "still doesn't accept profile 'dev': The sign-in has expired",
        ),
        (
            Exit::Code(0),
            Some(status(true, None, None)),
            "no identity came back",
        ),
    ];
    for (exit, whoami, says) in cases {
        let (outcome, account, _, error) = outcome(&exit, 300, "dev", whoami.as_ref());
        assert_eq!(outcome, LoginHelperOutcome::Failed, "{exit:?}");
        assert!(account.is_none());
        let error = error.unwrap();
        assert!(error.contains(says), "{error}");
    }
}

#[tokio::test]
async fn runs_are_logged_and_the_last_one_reads_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(LOG_FILE);
    let mut first = LoginHelperRun {
        name: "AWS login".into(),
        hash: "sha256:ab".into(),
        profile: "dev".into(),
        started_at: 1.0,
        finished_at: 2.0,
        exit_code: Some(1),
        outcome: LoginHelperOutcome::Failed,
        account_id: None,
        arn: None,
        error: Some("The login helper exited with code 1.".into()),
    };
    record(Some(path.clone()), &first, "bad [redacted]").await;
    first.outcome = LoginHelperOutcome::Ok;
    first.account_id = Some("123456789012".into());
    record(Some(path.clone()), &first, "").await;

    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.contains("\"kind\":\"aws_login_helper\""));
    assert!(text.contains("\"outputTail\":\"bad [redacted]\""));
    assert_eq!(last_run_in(&path), Some(first));
}

#[test]
fn the_last_run_reads_only_the_end_of_a_long_log() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(LOG_FILE);
    let old = "{\"note\": \"an older line\"}\n".repeat(20_000);
    let last = r#"{"name":"AWS login","hash":"sha256:ab","profile":"dev","startedAt":1.0,"finishedAt":2.0,"exitCode":0,"outcome":"ok","accountId":"123456789012","arn":null,"error":null}"#;
    std::fs::write(&path, format!("{old}{last}\n")).unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() > LAST_RUN_READ * 4);
    let run = last_run_in(&path).unwrap();
    assert_eq!(run.account_id.as_deref(), Some("123456789012"));
}
