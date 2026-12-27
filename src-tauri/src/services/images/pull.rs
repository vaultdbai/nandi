//! Every image Nandi pulls goes through the host's `docker pull`.
//!
//! The docker CLI reads the person's `~/.docker/config.json` (logins and
//! credential helpers) and sends the credential to the daemon; a pull made
//! with the engine API alone sends none, so a company mirror that wants a
//! sign-in refuses it. Nandi never reads those files. The reference is
//! pulled exactly as written: no rewriting to a company registry. The
//! company's Docker setup (proxy, DNS, a registry gateway, its CA) decides
//! where it goes.
//!
//! One classifier ([`classify`]) turns what Docker printed into a message
//! that names the image and says the next step.

use std::collections::HashMap;
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, BufReader};

use super::PullProgress;

/// What a failed pull was, by what Docker printed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullProblem {
    /// No `docker` program
    DockerMissing,
    /// The daemon isn't running
    DockerDown,
    /// No such image or tag
    NotFound,
    /// The registry wants a sign-in
    NotSignedIn,
    /// The registry's name doesn't resolve
    NoHost,
    /// Docker doesn't trust the registry's certificate
    Certificate,
    /// Refused, timed out, no route
    Unreachable,
    /// Anything else
    Other,
}

/// A failed pull: what it was and what Docker said
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullFailure {
    pub reference: String,
    pub problem: PullProblem,
    pub detail: String,
}

impl PullFailure {
    pub fn new(reference: &str, detail: &str) -> Self {
        Self {
            reference: reference.to_string(),
            problem: classify(detail),
            detail: detail.trim().to_string(),
        }
    }

    /// What went wrong and the one next step, naming the image
    pub fn message(&self) -> String {
        let (reference, detail) = (&self.reference, &self.detail);
        let host = registry_host(reference);
        match self.problem {
            PullProblem::DockerMissing => format!(
                "Couldn't download {reference}: the `docker` command isn't on this computer. \
                 Install Docker Desktop (or put the Docker CLI on the PATH), then try again."
            ),
            PullProblem::DockerDown => format!(
                "Couldn't download {reference}: Docker isn't running, or this account can't \
                 use it. Start Docker Desktop, then try again."
            ),
            PullProblem::NotFound => format!(
                "Couldn't download {reference} ({detail}). Check the name and tag. If it's on a \
                 private registry, run `docker login {host}` on this computer, then try again."
            ),
            PullProblem::NotSignedIn => format!(
                "{host} refused {reference} ({detail}). Run `docker login {host}` on this \
                 computer, then try again. Nandi uses your Docker sign-in and never stores it."
            ),
            PullProblem::Certificate => format!(
                "Docker doesn't trust {host}'s certificate, so {reference} wasn't downloaded \
                 ({detail}). Ask IT for the company root certificate and add it to Docker, then \
                 try again."
            ),
            PullProblem::NoHost | PullProblem::Unreachable => {
                let step = if self.problem == PullProblem::NoHost {
                    format!("Can't find {host}. Check the network or VPN.")
                } else {
                    format!("{host} isn't reachable. Check the network or VPN.")
                };
                format!(
                    "Couldn't download {reference}. {step} {} ({detail})",
                    blocked_host_advice(&host)
                )
            }
            PullProblem::Other => format!("Couldn't download {reference}: {host} said: {detail}"),
        }
    }
}

/// What to tell IT when a registry host can't be reached from Docker
fn blocked_host_advice(host: &str) -> String {
    if host == "ghcr.io" {
        "Your company's Docker setup doesn't reach ghcr.io. Ask IT to allow ghcr.io/vaultdbai \
         or route it through the company registry."
            .to_string()
    } else {
        format!(
            "If it stays like this, your company's Docker setup doesn't reach {host}: ask IT to \
             allow it or route it through the company registry."
        )
    }
}

/// The registry in an image reference: its first part when that looks like
/// a host, else Docker Hub
pub fn registry_host(reference: &str) -> String {
    match reference.split_once('/') {
        Some((first, _)) if first.contains('.') || first.contains(':') || first == "localhost" => {
            first.to_string()
        }
        _ => "docker.io".to_string(),
    }
}

/// A failed pull, by what Docker printed
pub fn classify(detail: &str) -> PullProblem {
    let text = detail.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    // Docker Hub answers a name that doesn't exist with "pull access
    // denied ... repository does not exist or may require 'docker login'":
    // a name to check first, then a sign-in.
    if has(&["does not exist"]) {
        PullProblem::NotFound
    } else if has(&["docker is not installed"]) {
        PullProblem::DockerMissing
    } else if has(&[
        // Also "permission denied while trying to connect to the Docker
        // daemon socket": not a registry's "denied"
        "connect to the docker daemon",
        "is the docker daemon running",
        "error during connect",
        "docker_engine",
    ]) {
        PullProblem::DockerDown
    } else if has(&["no such host", "server misbehaving", "name resolution"]) {
        PullProblem::NoHost
    } else if has(&["x509", "certificate", "tls:", "tls handshake"]) {
        PullProblem::Certificate
    } else if has(&[
        "unauthorized",
        "authentication required",
        "denied",
        "no basic auth",
        "403 forbidden",
    ]) {
        PullProblem::NotSignedIn
    } else if has(&[
        "manifest unknown",
        "no such manifest",
        "name unknown",
        "not found",
        "404",
    ]) {
        PullProblem::NotFound
    } else if has(&[
        "connection refused",
        "i/o timeout",
        "no route",
        "dial tcp",
        "timeout",
        "eof",
    ]) {
        PullProblem::Unreachable
    } else {
        PullProblem::Other
    }
}

/// How long a pull may print nothing before it counts as stuck. Without a
/// terminal the CLI prints only when a layer changes state, so one large
/// layer on a slow line is quiet for minutes.
const IDLE_LIMIT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// `docker pull -- <reference>` on the host, each output line to
/// `on_line`. `Err` is what Docker printed (see [`PullFailure`]). The
/// reference is passed as one argument after `--`: callers check it first
/// (`domain::agent::image_ref`).
pub(crate) async fn run(reference: &str, mut on_line: impl FnMut(&str)) -> Result<(), String> {
    let mut child = super::layer::docker_command()
        .args(["pull", "--", reference])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("docker is not installed or not on the PATH: {e}"))?;
    let mut out = child.stdout.take().map(|s| BufReader::new(s).lines());
    let mut err = child.stderr.take().map(|s| BufReader::new(s).lines());
    let mut errors: Vec<String> = Vec::new();
    while out.is_some() || err.is_some() {
        tokio::select! {
            // Nothing printed for this long: stuck. Returning drops the
            // child, which kills it (`kill_on_drop`).
            () = tokio::time::sleep(IDLE_LIMIT) => {
                return Err(format!(
                    "timeout: docker pull printed nothing for {} minutes",
                    IDLE_LIMIT.as_secs() / 60
                ));
            }
            line = async { out.as_mut().unwrap().next_line().await }, if out.is_some() => {
                match line {
                    Ok(Some(line)) => on_line(&line),
                    _ => out = None,
                }
            }
            line = async { err.as_mut().unwrap().next_line().await }, if err.is_some() => {
                match line {
                    Ok(Some(line)) => {
                        on_line(&line);
                        errors.push(line);
                    }
                    _ => err = None,
                }
            }
        }
    }
    let status = child
        .wait()
        .await
        .map_err(|e| format!("docker is not installed or not on the PATH: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(errors.join(" ").trim().to_string())
    }
}

/// Downloads `reference` with the host's Docker, as written
pub async fn pull(reference: &str, on_line: impl FnMut(&str)) -> Result<(), PullFailure> {
    run(reference, on_line)
        .await
        .map_err(|detail| PullFailure::new(reference, &detail))
}

/// Whether `reference` is on this computer's Docker, whoever built it
pub async fn is_here(reference: &str) -> Result<bool, String> {
    let docker = super::docker().await?;
    match docker.inspect_image(reference).await {
        Ok(_) => Ok(true),
        Err(bollard::errors::Error::DockerResponseServerError {
            status_code: 404, ..
        }) => Ok(false),
        Err(e) => Err(format!("Docker couldn't look at {reference}: {e}")),
    }
}

/// Pulls only when `here` says the image is missing. A third-party image
/// (a connector's own) is present when it is on this computer: it has no
/// Nandi sandbox label to check.
pub async fn ensure_with<H, P>(here: H, pull: P) -> Result<(), String>
where
    H: std::future::Future<Output = Result<bool, String>>,
    P: std::future::Future<Output = Result<(), String>>,
{
    if here.await.unwrap_or(false) {
        return Ok(());
    }
    pull.await
}

/// One `<layer id>: <status>` line of `docker pull`'s output
fn layer_line(line: &str) -> Option<(&str, &str)> {
    let (id, status) = line.split_once(": ")?;
    let is_id = id.len() >= 12 && id.chars().all(|c| c.is_ascii_hexdigit());
    is_id.then_some((id, status.trim()))
}

/// The layers a pull has seen and which are done. The CLI prints no byte
/// counters when its output isn't a terminal, so the bar is the share of
/// layers finished, of the registry's size when known.
#[derive(Debug, Default)]
pub struct LayerTally {
    /// layer id → finished
    layers: HashMap<String, bool>,
}

impl LayerTally {
    /// Takes one output line; whether the count of finished layers moved
    pub fn update(&mut self, line: &str) -> bool {
        let Some((id, status)) = layer_line(line) else {
            return false;
        };
        let done = matches!(
            status,
            "Download complete" | "Pull complete" | "Already exists"
        );
        let entry = self.layers.entry(id.to_string()).or_insert(false);
        let moved = done && !*entry;
        *entry |= done;
        moved
    }

    /// `total`: the registry's size. Without it only the finished layer
    /// count is known, and the bar stays empty.
    pub fn progress(&self, total: Option<u64>) -> PullProgress {
        let seen = self.layers.len() as u64;
        let done = self.layers.values().filter(|done| **done).count() as u64;
        match total {
            Some(total) if seen > 0 => PullProgress {
                done_bytes: total / seen * done,
                total_bytes: Some(total),
            },
            _ => PullProgress {
                done_bytes: 0,
                total_bytes: None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(reference: &str, detail: &str) -> PullFailure {
        PullFailure::new(reference, detail)
    }

    #[test]
    fn every_failure_names_the_image_and_one_next_step() {
        let cases = [
            (
                "ghcr.io/acme/tool:1",
                "Error response from daemon: unauthorized: authentication required",
                PullProblem::NotSignedIn,
                "docker login ghcr.io",
            ),
            (
                "registry.corp/team/app:2",
                "Get \"https://registry.corp/v2/\": dial tcp: lookup registry.corp: no such host",
                PullProblem::NoHost,
                "Can't find registry.corp",
            ),
            (
                "registry.corp/team/app:2",
                "tls: failed to verify certificate: x509: certificate signed by unknown authority",
                PullProblem::Certificate,
                "company root certificate",
            ),
            (
                "ghcr.io/acme/tool:9",
                "manifest unknown",
                PullProblem::NotFound,
                "Check the name and tag",
            ),
            (
                "registry.corp/team/app:2",
                "dial tcp 10.0.0.1:443: connect: connection refused",
                PullProblem::Unreachable,
                "registry.corp isn't reachable",
            ),
            (
                "x:1",
                "docker is not installed or not on the PATH: os error 2",
                PullProblem::DockerMissing,
                "Install Docker Desktop",
            ),
            (
                "x:1",
                "Cannot connect to the Docker daemon at unix:///var/run/docker.sock",
                PullProblem::DockerDown,
                "Start Docker Desktop",
            ),
            (
                "registry.corp/team/app:2",
                "timeout: docker pull printed nothing for 30 minutes",
                PullProblem::Unreachable,
                "registry.corp isn't reachable",
            ),
            ("x:1", "something odd", PullProblem::Other, "something odd"),
        ];
        for (reference, detail, problem, step) in cases {
            let failure = failure(reference, detail);
            assert_eq!(failure.problem, problem, "{detail}");
            let message = failure.message();
            assert!(message.contains(reference), "{message}");
            assert!(message.contains(step), "{message}");
        }
    }

    #[test]
    fn docker_hub_denied_for_a_missing_name_is_a_name_to_check_first() {
        let detail = "pull access denied for x/y, repository does not exist or may require \
                      'docker login': denied: requested access to the resource is denied";
        assert_eq!(classify(detail), PullProblem::NotFound);
    }

    #[test]
    fn a_socket_this_account_cant_use_is_docker_not_a_registry_sign_in() {
        let detail = "permission denied while trying to connect to the Docker daemon socket at \
                      unix:///var/run/docker.sock: connect: permission denied";
        assert_eq!(classify(detail), PullProblem::DockerDown);
    }

    #[test]
    fn a_blocked_ghcr_says_to_ask_it_to_allow_it_or_route_it() {
        let message = failure(
            "ghcr.io/vaultdbai/nandi-runtime:sandbox-6",
            "dial tcp: lookup ghcr.io: no such host",
        )
        .message();
        assert!(message.contains("ghcr.io/vaultdbai/nandi-runtime:sandbox-6"));
        assert!(message.contains(
            "Your company's Docker setup doesn't reach ghcr.io. Ask IT to allow \
             ghcr.io/vaultdbai or route it through the company registry."
        ));
        let other = failure("registry.corp/a:1", "i/o timeout").message();
        assert!(other.contains("doesn't reach registry.corp"), "{other}");
    }

    #[test]
    fn the_registry_is_the_first_part_when_it_looks_like_a_host() {
        assert_eq!(registry_host("ghcr.io/a/b:1"), "ghcr.io");
        assert_eq!(registry_host("localhost:5000/a"), "localhost:5000");
        assert_eq!(registry_host("python:3.12-slim"), "docker.io");
        assert_eq!(registry_host("vaultdbai/x:1"), "docker.io");
    }

    #[test]
    fn cli_lines_become_layer_progress() {
        let mut tally = LayerTally::default();
        assert!(!tally.update("sandbox-6: Pulling from vaultdbai/nandi-runtime"));
        assert!(!tally.update("a1b2c3d4e5f6: Pulling fs layer"));
        assert!(!tally.update("112233445566: Pulling fs layer"));
        assert!(!tally.update("a1b2c3d4e5f6: Waiting"));
        assert_eq!(
            tally.progress(Some(400)),
            PullProgress {
                done_bytes: 0,
                total_bytes: Some(400)
            }
        );
        assert!(tally.update("a1b2c3d4e5f6: Download complete"));
        // Complete twice counts once
        assert!(!tally.update("a1b2c3d4e5f6: Pull complete"));
        assert_eq!(tally.progress(Some(400)).done_bytes, 200);
        assert!(tally.update("112233445566: Already exists"));
        assert_eq!(tally.progress(Some(400)).done_bytes, 400);
        // Without the registry's size the bar has no total
        assert_eq!(tally.progress(None).total_bytes, None);
        assert!(!tally.update("Status: Downloaded newer image for x:1"));
    }

    #[tokio::test]
    async fn a_present_third_party_image_is_not_pulled_again() {
        let pulled = std::sync::atomic::AtomicBool::new(false);
        let mark = async {
            pulled.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        };
        ensure_with(async { Ok(true) }, mark).await.unwrap();
        assert!(!pulled.load(std::sync::atomic::Ordering::SeqCst));

        let mark = async {
            pulled.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        };
        ensure_with(async { Ok(false) }, mark).await.unwrap();
        assert!(pulled.load(std::sync::atomic::Ordering::SeqCst));
    }
}
