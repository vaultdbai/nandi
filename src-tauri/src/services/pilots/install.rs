//! Runs a pilot's install command through the platform shell, streaming
//! each output line to the UI as `pilot://install_output`.
//!
//! Commands come only from the built-in catalog (`catalog::all`, fixed
//! lines in Nandi's own code), never from a pack, a registry or user input.
//! That is why a whole line may go to `cmd /C` or `sh -c`: it is trusted.
//! A pilot defined by a pack must never reach `run`; give it an argv
//! started without a shell instead (see `connectors::host_command`).

use std::collections::VecDeque;
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;

use super::catalog::current_platform;
use crate::services::events::{self, EventBus, NandiEvent};

/// Package managers can be slow, but an install must not hang forever
const INSTALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// How many trailing output lines an install error carries
const ERROR_TAIL_LINES: usize = 20;

/// One line of install output.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PilotInstallOutput {
    pub pilot_id: String,
    /// `stdout` | `stderr`
    pub stream: &'static str,
    pub line: String,
}

impl NandiEvent for PilotInstallOutput {
    const NAME: &'static str = "pilot://install_output";
}

/// The shell invocation for `line` on `platform`: `cmd /C` on Windows,
/// `sh -c` elsewhere.
pub fn shell_command(platform: &str, line: &str) -> (&'static str, Vec<String>) {
    if platform == "windows" {
        ("cmd", vec!["/C".to_string(), line.to_string()])
    } else {
        ("sh", vec!["-c".to_string(), line.to_string()])
    }
}

/// `line` as a child process of the host shell, without a console window.
pub fn command(line: &str) -> Command {
    let (program, args) = shell_command(current_platform(), line);
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Runs `line` to completion. `Err` if it can't start, times out, or exits
/// non-zero.
pub async fn run(bus: &EventBus, pilot_id: &str, line: &str) -> Result<(), String> {
    log::info!("Installing pilot '{pilot_id}': {line}");
    let mut child = command(line)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Failed to run the install command: {e}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let finished = tokio::time::timeout(INSTALL_TIMEOUT, async {
        let (out_tail, err_tail) = tokio::join!(
            pump(bus, pilot_id, "stdout", stdout),
            pump(bus, pilot_id, "stderr", stderr),
        );
        let status = child.wait().await;
        status.map(|status| (status, error_tail(err_tail, out_tail)))
    })
    .await;
    match finished {
        Err(_) => Err(format!(
            "The install command didn't finish within {} minutes",
            INSTALL_TIMEOUT.as_secs() / 60
        )),
        Ok(Err(e)) => Err(format!("The install command failed: {e}")),
        Ok(Ok((status, _))) if status.success() => Ok(()),
        Ok(Ok((status, tail))) => {
            let headline = match status.code() {
                Some(code) => format!("The install command exited with code {code}"),
                None => "The install command was terminated".to_string(),
            };
            Err(if tail.is_empty() {
                headline
            } else {
                format!("{headline}:\n{tail}")
            })
        }
    }
}

/// The last lines of what the command said, secrets masked: stderr, or
/// stdout when it printed nothing there
fn error_tail(stderr: VecDeque<String>, stdout: VecDeque<String>) -> String {
    let lines = if stderr.is_empty() { stdout } else { stderr };
    let text = lines.into_iter().collect::<Vec<_>>().join("\n");
    text.trim().to_string()
}

async fn pump(
    bus: &EventBus,
    pilot_id: &str,
    stream: &'static str,
    reader: Option<impl AsyncRead + Unpin>,
) -> VecDeque<String> {
    let mut tail = VecDeque::new();
    let Some(reader) = reader else { return tail };
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        // The log on screen and the error both show the masked line
        let line = crate::audit::redact_text(&line);
        if tail.len() == ERROR_TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(line.clone());
        events::emit(
            bus,
            &PilotInstallOutput {
                pilot_id: pilot_id.to_string(),
                stream,
                line,
            },
        );
    }
    tail
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::events::tests::bus;

    #[test]
    fn uses_the_platform_shell() {
        assert_eq!(
            shell_command("windows", "pipx install x"),
            ("cmd", vec!["/C".to_string(), "pipx install x".to_string()])
        );
        for unix in ["macos", "linux"] {
            assert_eq!(
                shell_command(unix, "brew install x"),
                ("sh", vec!["-c".to_string(), "brew install x".to_string()])
            );
        }
    }

    #[tokio::test]
    async fn streams_output_and_reports_failure() {
        let (bus, sink) = bus();
        run(&bus, "p", "echo installed-ok").await.unwrap();
        let events = sink.take();
        let line = events
            .iter()
            .find(|(name, _)| *name == "pilot://install_output")
            .map(|(_, payload)| payload.clone())
            .expect("an output line");
        assert_eq!(line["pilotId"], "p");
        assert_eq!(line["stream"], "stdout");
        assert_eq!(line["line"].as_str().unwrap().trim(), "installed-ok");

        let error = run(&bus, "p", "exit 3").await.unwrap_err();
        assert!(error.contains("code 3"), "{error}");
    }

    #[tokio::test]
    async fn live_output_is_masked_before_it_is_emitted() {
        let (bus, sink) = bus();
        run(&bus, "p", "echo //r/:_authToken=supersecret123")
            .await
            .unwrap();
        let shown = sink
            .take()
            .into_iter()
            .filter(|(name, _)| *name == "pilot://install_output")
            .map(|(_, payload)| payload["line"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(shown.contains("[redacted]"), "{shown}");
        assert!(!shown.contains("supersecret123"), "{shown}");
    }

    #[tokio::test]
    async fn failure_carries_the_masked_tail_of_stderr() {
        let (bus, _sink) = bus();
        let command = "(for /L %i in (1,1,30) do @echo line%i 1>&2) & @echo token=ghp_abcdefghijklmnopqrstuvwxyz0123456789 1>&2 & exit 1";
        let unix = "i=1; while [ $i -le 30 ]; do echo line$i >&2; i=$((i+1)); done; echo token=ghp_abcdefghijklmnopqrstuvwxyz0123456789 >&2; exit 1";
        let line = if cfg!(windows) { command } else { unix };
        let error = run(&bus, "p", line).await.unwrap_err();
        assert!(error.contains("code 1"), "{error}");
        assert!(error.contains("line30"), "{error}");
        assert!(!error.lines().any(|l| l.trim() == "line5"), "{error}");
        assert!(!error.contains("ghp_abcdefghijklmnopqrstuvwxyz"), "{error}");
    }
}
