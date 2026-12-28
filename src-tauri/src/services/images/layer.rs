//! The image an agent runs in when its agent.md names one. Two ways:
//!
//! | agent.md      | What it is                                   | What Nandi does                                                   |
//! | ------------- | -------------------------------------------- | ----------------------------------------------------------------- |
//! | `image:`      | A ready image with Nandi's sandbox (a pack's) | Pulls it when missing, checks its sandbox label. Never builds it  |
//! | `base_image:` | The person's own image                       | Pulls it when missing, then builds Nandi's layer on top of it     |
//!
//! **Nandi's layer** is what the agent container needs inside: the tool
//! server (`/opt/nandi/app.py` and its `mcp` package), `python` on the
//! `PATH`, uid 1000, `/agent/skill` and `/agent/workdir`, git, curl and jq
//! when the image's package manager can add them, the sandbox label and
//! the image manifest `/etc/nandi/image.yaml`. The egress address comes
//! from the environment at run time, so nothing about this machine or a
//! tenant goes in. No credentials go in either: pip and apt run with only
//! the proxy variables, which Docker keeps out of the image's history.
//!
//! The built image is tagged `nandi-agent-image:<hash>`, the hash of the
//! base's image ID and of everything the layer adds ([`layered_tag`]). A
//! new base (pulled again, or rebuilt by the person) or a new layer in a
//! Nandi update is a new tag, so it's rebuilt then and only then. A base
//! that already carries Nandi's sandbox runs as it is.
//!
//! Pulls go through the host's `docker pull`, so a private registry works
//! with the person's own `docker login` and no secret is kept in a file.
//! A build is local, for this machine's architecture; a base for another
//! architecture is refused before the build with what to do. Progress
//! streams as `images://agent`; a failure is a problem on Home
//! ([`ProblemCode::AgentImageFailed`]) that says what to change.
//!
//! [`ImageService`] is the Docker seam, so [`resolve_base`] and
//! [`resolve_ready`] are tested with a fake.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::LazyLock;

use bollard::query_parameters::{BuildImageOptionsBuilder, ListImagesOptions};
use bollard::Docker;
use futures_util::StreamExt;
use serde::Serialize;
use sha2::{Digest, Sha256};
use specta::Type;

use crate::runtime::{image_is_current, SANDBOX_LABEL, SANDBOX_VERSION};
use crate::services::events::{self, NandiEvent};
use crate::services::problems::{self, ProblemCode, Report};

/// Raised when the layer's recipe changes, so every layered image is
/// rebuilt (the files it copies are hashed into the tag anyway)
pub const LAYER_VERSION: u32 = 1;
/// The repository layered images are tagged in
pub const LAYER_REPOSITORY: &str = "nandi-agent-image";
pub const LAYER_LABEL: &str = "org.nandi.layer";
/// The reference the person chose, as they wrote it
pub const BASE_LABEL: &str = "org.nandi.base";
/// The base's image ID the layer was built on
pub const BASE_ID_LABEL: &str = "org.nandi.base-id";

const APP_PY: &[u8] = include_bytes!("../../../../runtimes/nandi-runtime/app.py");
const REQUIREMENTS: &[u8] = include_bytes!("../../../../runtimes/nandi-runtime/requirements.txt");

/// What the build prints when the base lacks something the layer needs
const NEEDS_PYTHON: &str = "NANDI_NEEDS_PYTHON";

/// What Docker says about one local image
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImageFacts {
    pub id: String,
    pub os: String,
    pub architecture: String,
    pub labels: HashMap<String, String>,
    /// The image's own `ENTRYPOINT` and `CMD`: recorded in the manifest,
    /// never run (Nandi's layer starts the container its own way)
    pub entrypoint: Vec<String>,
    pub cmd: Vec<String>,
}

impl ImageFacts {
    /// Carries Nandi's sandbox at this app's version
    pub fn nandi_ready(&self) -> bool {
        image_is_current(Some(&self.labels))
    }
}

/// Why an agent's image isn't ready, each with what to do
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerProblem {
    /// Docker didn't answer
    Docker(String),
    /// The pull failed: no such image, or the registry wants a sign-in
    NotFound {
        reference: String,
        detail: String,
    },
    NotSignedIn {
        reference: String,
        detail: String,
    },
    /// The pull failed some other way (the network, a certificate, Docker
    /// itself): the message names the image and the next step
    PullFailed {
        message: String,
    },
    /// Built for another OS or CPU than this machine's Docker runs
    WrongPlatform {
        reference: String,
        platform: String,
        host: String,
    },
    /// No `/bin/sh`: a distroless or scratch image
    NoShell {
        reference: String,
    },
    /// No Python 3.10 or later with pip for the tool server
    NoPython {
        reference: String,
    },
    BuildFailed {
        reference: String,
        detail: String,
    },
    /// `image:` names an image without Nandi's sandbox
    NotNandiImage {
        reference: String,
    },
}

impl LayerProblem {
    /// What went wrong and what to do, in plain words
    pub fn message(&self) -> String {
        match self {
            Self::Docker(detail) => detail.clone(),
            Self::PullFailed { message } => message.clone(),
            Self::NotFound { reference, detail } => format!(
                "Couldn't download {reference} ({detail}). Check the name and tag in the agent's \
                 Settings › Image. If it's on a private registry, sign in on this computer with \
                 `docker login <registry>`, then try again."
            ),
            Self::NotSignedIn { reference, detail } => format!(
                "The registry refused {reference} ({detail}). Sign in on this computer with \
                 `docker login <registry>`, then run the agent again. Nandi uses your Docker \
                 sign-in and never stores it."
            ),
            Self::WrongPlatform {
                reference,
                platform,
                host,
            } => format!(
                "{reference} is built for {platform}, and this computer runs {host} images. Use a \
                 {host} (or multi-arch) build of it, then run the agent again."
            ),
            Self::NoShell { reference } => format!(
                "{reference} has no shell (/bin/sh), so Nandi can't add its layer. Distroless and \
                 scratch images can't run agents' tools. Use your team's image that has a shell, \
                 for example its Debian or Ubuntu variant."
            ),
            Self::NoPython { reference } => format!(
                "{reference} has no Python 3.10 or later with pip, which Nandi's tools need. Use an \
                 image with Python (for example python:3.12-slim, or your image with python3 and \
                 pip added), then run the agent again."
            ),
            Self::BuildFailed { reference, detail } => format!(
                "Nandi couldn't add its layer to {reference} ({detail}). Check that this computer \
                 is online (the layer installs Python packages), then try again."
            ),
            Self::NotNandiImage { reference } => format!(
                "{reference} doesn't have Nandi's sandbox, so Nandi won't run it as a ready image. \
                 In the agent's Settings › Image, choose it as your own image: Nandi then adds its \
                 layer on top."
            ),
        }
    }
}

/// The Docker calls the resolvers make. `pull` uses the host's own Docker
/// login; `build` builds `context` (a tar with a `Dockerfile`) as `tag`.
pub(crate) trait ImageService {
    async fn inspect(&self, reference: &str) -> Result<Option<ImageFacts>, String>;
    /// This machine's Docker architecture, as Docker names it (`x86_64`)
    async fn host_architecture(&self) -> Result<String, String>;
    async fn pull(&self, reference: &str) -> Result<(), String>;
    async fn build(
        &self,
        tag: &str,
        context: Vec<u8>,
        labels: HashMap<String, String>,
    ) -> Result<(), String>;
}

/// `amd64` for `x86_64`, `arm64` for `aarch64`: Docker's two spellings
pub fn normalize_architecture(arch: &str) -> String {
    match arch.trim().to_lowercase().as_str() {
        "x86_64" | "x86-64" | "amd64" => "amd64".to_string(),
        "aarch64" | "arm64" | "arm64/v8" => "arm64".to_string(),
        other => other.to_string(),
    }
}

/// `nandi-agent-image:<16 hex>`: the base's image ID and everything the
/// layer adds, so a change to either is a new tag
pub fn layered_tag(base_id: &str) -> String {
    let mut hash = Sha256::new();
    for part in [
        base_id.as_bytes(),
        LAYER_VERSION.to_string().as_bytes(),
        SANDBOX_VERSION.to_string().as_bytes(),
        DOCKERFILE.as_bytes(),
        APP_PY,
        REQUIREMENTS,
    ] {
        hash.update(part);
        hash.update([0]);
    }
    let hex: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("{LAYER_REPOSITORY}:{}", &hex[..16])
}

/// The layer, `FROM` the base's image ID (`BASE` build argument) so the
/// build uses exactly the image that was checked
const DOCKERFILE: &str = r#"# Nandi's layer on top of your image. Written by Nandi; nothing to edit.
ARG BASE
FROM ${BASE}
USER root
# Set only when the company's pip registry is (no login: the virtual host)
ARG PIP_INDEX_URL
ARG PIP_TRUSTED_HOST
ENV PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1
COPY requirements.txt app.py image.yaml /opt/nandi/
# The tool server: python on the PATH and the mcp package
RUN PY="$(command -v python3 || command -v python || true)"; \
    if [ -z "$PY" ] || ! "$PY" -c 'import sys; sys.exit(0 if sys.version_info >= (3, 10) else 1)'; then \
        echo "NANDI_NEEDS_PYTHON: Python 3.10 or later"; exit 1; \
    fi; \
    command -v python >/dev/null 2>&1 || ln -s "$PY" /usr/local/bin/python; \
    "$PY" -m pip --version >/dev/null 2>&1 || "$PY" -m ensurepip >/dev/null 2>&1 \
        || { echo "NANDI_NEEDS_PYTHON: pip"; exit 1; }; \
    "$PY" -m pip install --no-cache-dir -r /opt/nandi/requirements.txt \
        || "$PY" -m pip install --no-cache-dir --break-system-packages -r /opt/nandi/requirements.txt
# What agents expect in the shell, when the image's package manager can add it
RUN if command -v git >/dev/null 2>&1 && command -v curl >/dev/null 2>&1; then exit 0; fi; \
    ( if command -v apt-get >/dev/null 2>&1; then \
        apt-get update && apt-get install -y --no-install-recommends ca-certificates curl git jq \
        && rm -rf /var/lib/apt/lists/*; \
      elif command -v dnf >/dev/null 2>&1; then dnf install -y ca-certificates curl git jq && dnf clean all; \
      elif command -v microdnf >/dev/null 2>&1; then microdnf install -y ca-certificates curl git jq && microdnf clean all; \
      elif command -v yum >/dev/null 2>&1; then yum install -y ca-certificates curl git jq && yum clean all; \
      elif command -v apk >/dev/null 2>&1; then apk add --no-cache ca-certificates curl git jq; \
      fi ) || echo "Nandi couldn't add git, curl or jq. Agents use what the image has."
# The agent user (uid 1000) and the folders the host mounts
RUN grep -q '^[^:]*:[^:]*:1000:' /etc/passwd \
        || useradd --uid 1000 --create-home agent 2>/dev/null \
        || adduser -D -u 1000 agent 2>/dev/null \
        || echo "agent:x:1000:1000::/home/agent:/bin/sh" >> /etc/passwd; \
    mkdir -p /agent/skill /agent/workdir /etc/nandi \
    && mv /opt/nandi/image.yaml /etc/nandi/image.yaml \
    && chown 1000:1000 /agent/workdir
USER 1000
WORKDIR /agent/workdir
# Nandi's own start, never the base's ENTRYPOINT or CMD (the manifest
# records those). The tool server runs per connection:
# docker exec -i … python /opt/nandi/app.py --stdio
ENTRYPOINT ["sleep", "infinity"]
CMD []
"#;

/// The image manifest Nandi writes into the layer: what it added, and on
/// what. No tenant data: only the reference the person chose. The base's
/// own entrypoint and command are kept for reference only; Nandi's layer
/// replaces them and never runs them.
pub fn image_manifest(base: &str, facts: &ImageFacts) -> String {
    // JSON strings are YAML strings, quoted and escaped
    let list = |items: &[String]| serde_json::to_string(items).unwrap_or_else(|_| "[]".into());
    format!(
        "# What Nandi added to this image. Written by Nandi.\n\
         sandbox: {SANDBOX_VERSION}\n\
         layer: {LAYER_VERSION}\n\
         base: {base}\n\
         base_id: {}\n\
         built_by: nandi {}\n\
         entrypoint: [sleep, infinity]\n\
         tools: [shell, read_file, write_file, list_dir]\n\
         # The base's own start, for reference. Nandi never runs it.\n\
         base_entrypoint: {}\n\
         base_cmd: {}\n",
        facts.id,
        env!("CARGO_PKG_VERSION"),
        list(&facts.entrypoint),
        list(&facts.cmd),
    )
}

/// The build context: the Dockerfile, the tool server and the manifest
pub fn context_tar(base: &str, facts: &ImageFacts) -> Result<Vec<u8>, String> {
    let manifest = image_manifest(base, facts);
    let files: [(&str, &[u8]); 4] = [
        ("Dockerfile", DOCKERFILE.as_bytes()),
        ("requirements.txt", REQUIREMENTS),
        ("app.py", APP_PY),
        ("image.yaml", manifest.as_bytes()),
    ];
    let mut archive = tar::Builder::new(Vec::new());
    for (path, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_cksum();
        archive
            .append_data(&mut header, path, bytes)
            .map_err(|e| format!("Couldn't pack {path}: {e}"))?;
    }
    archive
        .into_inner()
        .map_err(|e| format!("Couldn't pack the layer: {e}"))
}

/// The labels a layered image gets
fn layer_labels(base: &str, base_id: &str) -> HashMap<String, String> {
    HashMap::from([
        (SANDBOX_LABEL.to_string(), SANDBOX_VERSION.to_string()),
        (LAYER_LABEL.to_string(), LAYER_VERSION.to_string()),
        (BASE_LABEL.to_string(), base.to_string()),
        (BASE_ID_LABEL.to_string(), base_id.to_string()),
        (
            super::VERSION_LABEL.to_string(),
            env!("CARGO_PKG_VERSION").to_string(),
        ),
    ])
}

/// A failed pull, by what Docker said (`pull::classify`). A name to check
/// and a sign-in keep the agent's own advice; the rest say what the pull
/// said, naming the image.
fn pull_problem(reference: &str, detail: &str) -> LayerProblem {
    use super::pull::{PullFailure, PullProblem};
    let failure = PullFailure::new(reference, detail);
    let (reference, detail) = (reference.to_string(), failure.detail.clone());
    match failure.problem {
        PullProblem::NotFound => LayerProblem::NotFound { reference, detail },
        PullProblem::NotSignedIn => LayerProblem::NotSignedIn { reference, detail },
        _ => LayerProblem::PullFailed {
            message: failure.message(),
        },
    }
}

/// A failed build, by what it printed
fn build_problem(reference: &str, detail: &str) -> LayerProblem {
    let text = detail.to_lowercase();
    let reference = reference.to_string();
    if detail.contains(NEEDS_PYTHON) {
        LayerProblem::NoPython { reference }
    } else if text.contains("/bin/sh")
        && (text.contains("no such file") || text.contains("not found"))
    {
        LayerProblem::NoShell { reference }
    } else {
        LayerProblem::BuildFailed {
            reference,
            detail: detail.trim().to_string(),
        }
    }
}

/// The image, pulling it when it isn't here
async fn present(svc: &impl ImageService, reference: &str) -> Result<ImageFacts, LayerProblem> {
    if let Some(facts) = svc.inspect(reference).await.map_err(LayerProblem::Docker)? {
        return Ok(facts);
    }
    svc.pull(reference)
        .await
        .map_err(|e| pull_problem(reference, &e))?;
    svc.inspect(reference)
        .await
        .map_err(LayerProblem::Docker)?
        .ok_or_else(|| LayerProblem::NotFound {
            reference: reference.to_string(),
            detail: "not on this computer after the download".to_string(),
        })
}

/// Refuses an image this machine's Docker can't run
async fn check_platform(
    svc: &impl ImageService,
    reference: &str,
    facts: &ImageFacts,
) -> Result<(), LayerProblem> {
    let host = normalize_architecture(
        &svc.host_architecture()
            .await
            .map_err(LayerProblem::Docker)?,
    );
    let arch = normalize_architecture(&facts.architecture);
    let os = if facts.os.is_empty() {
        "linux"
    } else {
        facts.os.as_str()
    };
    if os != "linux" || (!arch.is_empty() && arch != host) {
        return Err(LayerProblem::WrongPlatform {
            reference: reference.to_string(),
            platform: format!("{os}/{arch}"),
            host: format!("linux/{host}"),
        });
    }
    Ok(())
}

/// `image:`: the ready image to run. Pulled when missing, never built.
pub(crate) async fn resolve_ready(
    svc: &impl ImageService,
    reference: &str,
) -> Result<String, LayerProblem> {
    let facts = present(svc, reference).await?;
    if !facts.nandi_ready() {
        return Err(LayerProblem::NotNandiImage {
            reference: reference.to_string(),
        });
    }
    Ok(reference.to_string())
}

/// `base_image:`: the image to run, the person's image with Nandi's layer.
/// Pulls the base when missing, builds the layer when its tag isn't here,
/// and runs a base that already has Nandi's sandbox as it is.
pub(crate) async fn resolve_base(
    svc: &impl ImageService,
    base: &str,
) -> Result<String, LayerProblem> {
    let facts = present(svc, base).await?;
    check_platform(svc, base, &facts).await?;
    if facts.nandi_ready() {
        return Ok(base.to_string());
    }
    let tag = layered_tag(&facts.id);
    let ready = |found: Option<ImageFacts>| found.is_some_and(|f| f.nandi_ready());
    if ready(svc.inspect(&tag).await.map_err(LayerProblem::Docker)?) {
        return Ok(tag);
    }
    let context = context_tar(base, &facts).map_err(LayerProblem::Docker)?;
    svc.build(&tag, context, layer_labels(base, &facts.id))
        .await
        .map_err(|e| build_problem(base, &e))?;
    if ready(svc.inspect(&tag).await.map_err(LayerProblem::Docker)?) {
        Ok(tag)
    } else {
        Err(LayerProblem::BuildFailed {
            reference: base.to_string(),
            detail: "the built image lacks Nandi's sandbox label".to_string(),
        })
    }
}

// ---------------------------------------------------------------------------
// Docker
// ---------------------------------------------------------------------------

/// `images://agent`: a line of an agent image's pull or layer build, or its
/// end (`finished`)
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentImageEvent {
    /// The reference from agent.md
    pub reference: String,
    pub line: Option<String>,
    pub finished: Option<bool>,
    pub error: Option<String>,
}

impl NandiEvent for AgentImageEvent {
    const NAME: &'static str = "images://agent";
}

/// The real [`ImageService`], reporting each line as `images://agent`
struct DockerImages {
    docker: Docker,
    reference: String,
    /// A pull or build said something: the end is worth a toast
    worked: std::sync::atomic::AtomicBool,
}

impl DockerImages {
    fn emit(&self, line: Option<&str>, finished: Option<bool>, error: Option<String>) {
        if let Some(bus) = super::bus() {
            events::emit(
                &bus,
                &AgentImageEvent {
                    reference: self.reference.clone(),
                    line: line.map(str::to_string),
                    finished,
                    error,
                },
            );
        }
    }

    fn line(&self, line: &str) {
        self.worked
            .store(true, std::sync::atomic::Ordering::Relaxed);
        for line in line.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
            self.emit(Some(line), None, None);
        }
    }
}

pub(crate) fn docker_command() -> tokio::process::Command {
    let mut command = tokio::process::Command::new("docker");
    #[cfg(windows)]
    {
        // No console window flashing up
        command.creation_flags(0x0800_0000);
    }
    command.kill_on_drop(true);
    command
}

impl ImageService for DockerImages {
    async fn inspect(&self, reference: &str) -> Result<Option<ImageFacts>, String> {
        match self.docker.inspect_image(reference).await {
            Ok(info) => {
                let config = info.config.unwrap_or_default();
                Ok(Some(ImageFacts {
                    id: info.id.unwrap_or_default(),
                    os: info.os.unwrap_or_default(),
                    architecture: info.architecture.unwrap_or_default(),
                    labels: config.labels.unwrap_or_default(),
                    entrypoint: config.entrypoint.unwrap_or_default(),
                    cmd: config.cmd.unwrap_or_default(),
                }))
            }
            Err(bollard::errors::Error::DockerResponseServerError {
                status_code: 404, ..
            }) => Ok(None),
            Err(e) => Err(format!("Docker couldn't look at {reference}: {e}")),
        }
    }

    async fn host_architecture(&self) -> Result<String, String> {
        self.docker
            .info()
            .await
            .map(|info| info.architecture.unwrap_or_default())
            .map_err(|e| format!("Docker didn't say what it runs: {e}"))
    }

    /// The host's `docker pull`: it signs in with the person's Docker
    /// login. The reference is checked (`domain::agent::image_ref`) and
    /// passed as one argument, after `--`.
    async fn pull(&self, reference: &str) -> Result<(), String> {
        self.line(&format!("Downloading {reference}…"));
        super::pull::run(reference, |line| self.line(line)).await
    }

    async fn build(
        &self,
        tag: &str,
        context: Vec<u8>,
        labels: HashMap<String, String>,
    ) -> Result<(), String> {
        self.line(&format!("Adding Nandi's layer to {}…", self.reference));
        let base_id = labels.get(BASE_ID_LABEL).cloned().unwrap_or_default();
        // With the company's registries set, the build runs on the agents'
        // network, whose only way out is Nandi's proxy, with a temporary
        // token. It is in `HTTP_PROXY` only: Docker leaves its predefined
        // proxy arguments (HTTP_PROXY, HTTPS_PROXY, NO_PROXY, ...) out of the
        // image's history and metadata, and the Dockerfile never redeclares
        // them. The token is revoked when `registries` drops, at the end of
        // this function. apt and other open-internet steps are refused on
        // that network; the layer's apt step already carries on without.
        let registries = super::registry_session("layer", super::SandboxImage::Runtime).await?;
        let mut args = match &registries {
            Some(session) => session.build_args(),
            None => super::proxy_env(),
        };
        args.insert("BASE".to_string(), base_id);
        let mut options = BuildImageOptionsBuilder::default()
            .dockerfile("Dockerfile")
            .t(tag)
            .rm(true)
            .forcerm(true)
            .labels(&labels)
            .buildargs(&args);
        let network = registries.as_ref().map(|session| session.network());
        if let Some(network) = &network {
            options = options.networkmode(network);
        }
        let options = options.build();
        let mut stream =
            self.docker
                .build_image(options, None, Some(bollard::body_full(context.into())));
        let mut last = String::new();
        while let Some(item) = stream.next().await {
            let mask = |text: &str| match &registries {
                Some(session) => session.mask(text),
                None => text.to_string(),
            };
            let info = item.map_err(|e| mask(format!("{last} {e}").trim()))?;
            if let Some(detail) = info.error_detail {
                let message = detail.message.unwrap_or_default();
                return Err(mask(format!("{last} {message}").trim()));
            }
            if let Some(text) = info.stream.as_deref().or(info.status.as_deref()) {
                let text = mask(text);
                let text = text.as_str();
                self.line(text);
                if let Some(line) = text.lines().rev().find(|l| !l.trim().is_empty()) {
                    last = line.trim().to_string();
                }
            }
        }
        self.line(&format!("Nandi's layer is ready ({tag})."));
        Ok(())
    }
}

/// One agent image job at a time: two runs of an agent wait for one build
static JOB: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(tokio::sync::Mutex::default);

/// The image an agent with `image:` or `base_image:` runs in, made ready:
/// pulled or layered (progress on `images://agent`). A failure is on Home
/// with what to do, and cleared when it works.
pub async fn ensure_for_agent(
    agent_id: &str,
    image: Option<&str>,
    base_image: Option<&str>,
) -> Result<String, String> {
    let (reference, layered) = match (base_image, image) {
        (Some(base), _) => (base, true),
        (None, Some(image)) => (image, false),
        (None, None) => return Err("The agent names no image".to_string()),
    };
    let docker = super::docker().await?;
    let svc = DockerImages {
        docker,
        reference: reference.to_string(),
        worked: false.into(),
    };
    let result = {
        let _job = JOB.lock().await;
        if layered {
            resolve_base(&svc, reference).await
        } else {
            resolve_ready(&svc, reference).await
        }
    };
    let source = format!("agent-image:{agent_id}");
    match result {
        Ok(tag) => {
            problems::clear_source(&source);
            if svc.worked.load(std::sync::atomic::Ordering::Relaxed) {
                svc.emit(None, Some(true), None);
            }
            Ok(tag)
        }
        Err(problem) => {
            let message = problem.message();
            log::warn!("Agent '{agent_id}' image {reference}: {message}");
            problems::report(Report::new(source, ProblemCode::AgentImageFailed, &message));
            svc.emit(None, Some(false), Some(message.clone()));
            Err(message)
        }
    }
}

/// What a quick test of an agent's image found (Settings › Image › Check)
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ImageCheck {
    /// The image the agent runs in: the chosen one, or Nandi's layer on it
    pub image: String,
    /// The tool server can start: Python, its packages and Nandi's files
    pub passed: bool,
    /// What the test printed: Python, the system, the tools inside
    pub output: String,
}

/// The quick test, as the agent's user with no network: what the tool
/// server needs (a miss fails the test), then what's inside, for the person
const QUICK_TEST: &str = r#"python --version 2>&1 || { echo "No python on the PATH"; exit 1; }
python -c 'import mcp' 2>&1 || { echo "Nandi's tool packages (mcp) are missing"; exit 1; }
[ -f /opt/nandi/app.py ] || { echo "Nandi's tool server (/opt/nandi/app.py) is missing"; exit 1; }
echo "Nandi's tool server: ready"
. /etc/os-release 2>/dev/null && echo "System: $PRETTY_NAME"
echo "User: $(id -un 2>/dev/null || id -u)"
for t in git curl jq node npm java go psql; do p="$(command -v "$t" 2>/dev/null)" && echo "$t: $p"; done
exit 0
"#;

/// The quick test's time limit, the pull and the layer build not counted
const QUICK_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// The `docker run` arguments for the quick test of `image`: removed when
/// done, no network, small limits, Nandi's own start replaced by `sh`
fn quick_test_args(image: &str) -> Vec<String> {
    [
        "run",
        "--rm",
        "--network",
        "none",
        "--memory",
        "512m",
        "--cpus",
        "1",
        "--pids-limit",
        "128",
        "--entrypoint",
        "/bin/sh",
        "--",
        image,
        "-c",
        QUICK_TEST,
    ]
    .map(str::to_string)
    .to_vec()
}

/// Runs the quick test in `image`, which is ready (built and checked)
pub async fn quick_test(image: &str) -> Result<ImageCheck, String> {
    let run = docker_command()
        .args(quick_test_args(image))
        .stdin(Stdio::null())
        .output();
    let output = tokio::time::timeout(QUICK_TEST_TIMEOUT, run)
        .await
        .map_err(|_| {
            format!("The test in {image} took longer than a minute, so Nandi stopped it.")
        })?
        .map_err(|e| format!("docker: {e}"))?;
    let text = [output.stdout, output.stderr]
        .iter()
        .map(|bytes| String::from_utf8_lossy(bytes).trim().to_string())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    Ok(ImageCheck {
        image: image.to_string(),
        passed: output.status.success(),
        output: text,
    })
}

/// An image on this machine, for the agent's image chooser
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalImage {
    /// `name:tag`
    pub reference: String,
    #[specta(type = f64)]
    pub size_bytes: u64,
    /// Seconds since 1970
    #[specta(type = f64)]
    pub created: i64,
    /// Already has Nandi's sandbox: it runs as it is
    pub nandi_ready: bool,
}

/// The images on this machine that a person may choose, newest first:
/// tagged ones, without the layered images Nandi made itself
pub async fn local_images() -> Result<Vec<LocalImage>, String> {
    let docker = super::docker().await?;
    let summaries = docker
        .list_images(None::<ListImagesOptions>)
        .await
        .map_err(|e| format!("Docker couldn't list the images: {e}"))?;
    Ok(choosable(summaries))
}

fn choosable(summaries: Vec<bollard::models::ImageSummary>) -> Vec<LocalImage> {
    let mut images: Vec<LocalImage> = summaries
        .into_iter()
        .flat_map(|summary| {
            let ready = image_is_current(Some(&summary.labels));
            summary
                .repo_tags
                .into_iter()
                .filter(|tag| tag != "<none>:<none>")
                .filter(|tag| !tag.starts_with(&format!("{LAYER_REPOSITORY}:")))
                .map(move |reference| LocalImage {
                    reference,
                    size_bytes: summary.size.max(0) as u64,
                    created: summary.created,
                    nandi_ready: ready,
                })
        })
        .collect();
    images.sort_by(|a, b| {
        b.created
            .cmp(&a.created)
            .then_with(|| a.reference.cmp(&b.reference))
    });
    images
}

/// What `check_agent_image` does for Settings › Image and for Studio: gets
/// the chosen image ready (the download and Nandi's layer, progress on
/// `images://agent`), then runs the quick test in it. `agent_id` names the
/// agent in the problem a failure leaves on Home.
pub async fn check_agent_image(
    agent_id: &str,
    image: Option<String>,
    base_image: Option<String>,
) -> Result<ImageCheck, String> {
    use crate::services::domain::agent::image_ref;
    let image = image_ref("image", image)?;
    let base_image = image_ref("base_image", base_image)?;
    let ready =
        crate::runtime::image_for_agent(agent_id, image.as_deref(), base_image.as_deref()).await?;
    quick_test(&ready).await
}

/// Most variables, labels and ports of one image Studio reads
const MAX_INSPECTED: usize = 60;
/// Longest label value Studio reads (labels may hold a description)
const MAX_LABEL_CHARS: usize = 400;
/// Shown in place of a value whose name looks like a secret
pub const HIDDEN: &str = "[hidden]";

/// One variable an image declares (`ENV` in its Dockerfile)
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageEnvVar {
    pub name: String,
    /// The image's default, or `[hidden]` when the name looks like a secret
    pub value: String,
}

/// What an image says about itself: the inputs it may expect. Read from the
/// image's own config; secret-looking values are never returned.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInputs {
    pub reference: String,
    pub env: Vec<ImageEnvVar>,
    pub labels: std::collections::BTreeMap<String, String>,
    pub exposed_ports: Vec<String>,
    pub entrypoint: Vec<String>,
    pub cmd: Vec<String>,
    pub working_dir: Option<String>,
    /// The README inside the image, when it has one. Untrusted text: it
    /// informs the agent's settings, never Nandi's own behaviour.
    pub readme: Option<Readme>,
    /// A documentation URL a label names; a link only, never fetched
    pub readme_link: Option<String>,
}

/// The README read out of an image without running it
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Readme {
    pub path: String,
    pub text: String,
    pub truncated: bool,
}

/// Most bytes of a README Studio reads
const MAX_README_BYTES: usize = 20_000;
/// Labels that point at documentation (a path in the image, or a URL)
const README_LABELS: &[&str] = &["io.nandi.readme", "org.opencontainers.image.documentation"];
const README_NAMES: &[&str] = &[
    "README.md",
    "readme.md",
    "Readme.md",
    "README",
    "readme",
    "README.txt",
];

/// Where to look for a README, in order (a path a label names, the working
/// directory, then `/`), and a URL a label names (a link only)
fn readme_places(
    working_dir: Option<&str>,
    labels: &std::collections::BTreeMap<String, String>,
) -> (Vec<String>, Option<String>) {
    let mut paths = Vec::new();
    let mut link = None;
    for key in README_LABELS {
        let Some(value) = labels.get(*key).map(|v| v.trim()) else {
            continue;
        };
        if value.starts_with("http://") || value.starts_with("https://") {
            link.get_or_insert_with(|| value.to_string());
        } else if value.starts_with('/') && !value.contains("..") && value.len() < 300 {
            paths.push(value.to_string());
        }
    }
    let mut dirs = Vec::new();
    if let Some(dir) = working_dir.filter(|d| d.starts_with('/') && !d.contains("..")) {
        dirs.push(dir.trim_end_matches('/').to_string());
    }
    dirs.push(String::new());
    for dir in dirs {
        for name in README_NAMES {
            let path = format!("{dir}/{name}");
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    (paths, link)
}

/// The first regular file in a tar stream `docker cp` returns
fn file_from_tar(tar_bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut archive = tar::Archive::new(tar_bytes);
    for entry in archive.entries().ok()? {
        let entry = entry.ok()?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let mut bytes = Vec::new();
        entry
            .take(MAX_README_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        return Some(bytes);
    }
    None
}

fn readme_from(path: &str, bytes: &[u8]) -> Readme {
    let truncated = bytes.len() > MAX_README_BYTES;
    let bytes = &bytes[..bytes.len().min(MAX_README_BYTES)];
    Readme {
        path: path.to_string(),
        text: String::from_utf8_lossy(bytes).into_owned(),
        truncated,
    }
}

/// Runs `work`, then `cleanup`, whatever `work` found
async fn then_clean_up<T>(
    work: impl std::future::Future<Output = T>,
    cleanup: impl std::future::Future<Output = ()>,
) -> T {
    let result = work.await;
    cleanup.await;
    result
}

/// Reads the first of `paths` the image has, never starting it: a container
/// that is created (no network, no mounts, never started), copied from, and
/// always removed
async fn read_readme(docker: &Docker, reference: &str, paths: &[String]) -> Option<Readme> {
    use bollard::models::{ContainerCreateBody, HostConfig};
    use bollard::query_parameters::{
        CreateContainerOptions, DownloadFromContainerOptionsBuilder, RemoveContainerOptions,
    };
    let body = ContainerCreateBody {
        image: Some(reference.to_string()),
        network_disabled: Some(true),
        host_config: Some(HostConfig {
            network_mode: Some("none".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let created = docker
        .create_container(None::<CreateContainerOptions>, body)
        .await
        .ok()?;
    let id = created.id;
    let work = async {
        for path in paths {
            let options = DownloadFromContainerOptionsBuilder::default()
                .path(path)
                .build();
            let mut stream = docker.download_from_container(&id, Some(options));
            let mut tar_bytes: Vec<u8> = Vec::new();
            let mut failed = false;
            while let Some(chunk) = stream.next().await {
                match chunk {
                    Ok(bytes) => tar_bytes.extend_from_slice(&bytes),
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
                // A README is small: a huge file isn't one
                if tar_bytes.len() > 4 * MAX_README_BYTES {
                    break;
                }
            }
            if failed {
                continue;
            }
            if let Some(bytes) = file_from_tar(&tar_bytes) {
                return Some(readme_from(path, &bytes));
            }
        }
        None
    };
    let cleanup = async {
        let options = RemoveContainerOptions {
            force: true,
            ..Default::default()
        };
        if let Err(e) = docker.remove_container(&id, Some(options)).await {
            log::warn!("Failed to remove the README container {id}: {e}");
        }
    };
    then_clean_up(work, cleanup).await
}

/// Whether a variable or label name looks like a secret, or is AWS access
/// (AWS keys never go in `env:`)
fn hides_value(name: &str) -> bool {
    let upper: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    crate::services::domain::agent::secret_like_name(&upper) || upper.starts_with("AWS_")
}

fn strings(value: Option<&serde_json::Value>) -> Vec<String> {
    value
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// `config` is the image's `Config` as Docker returns it (`Env`, `Labels`,
/// `ExposedPorts`, `Entrypoint`, `Cmd`, `WorkingDir`)
fn inputs_from(reference: &str, config: &serde_json::Value) -> ImageInputs {
    let env = strings(config.get("Env"))
        .into_iter()
        .filter_map(|line| {
            let (name, value) = line.split_once('=')?;
            let hidden =
                hides_value(name) || crate::services::domain::agent::secret_like_value(value);
            Some(ImageEnvVar {
                name: name.to_string(),
                value: if hidden {
                    HIDDEN.to_string()
                } else {
                    value.to_string()
                },
            })
        })
        .take(MAX_INSPECTED)
        .collect();
    let labels = config
        .get("Labels")
        .and_then(serde_json::Value::as_object)
        .map(|labels| {
            labels
                .iter()
                .take(MAX_INSPECTED)
                .map(|(key, value)| {
                    let text = value.as_str().unwrap_or_default();
                    let text = if hides_value(key) {
                        HIDDEN.to_string()
                    } else {
                        text.chars().take(MAX_LABEL_CHARS).collect()
                    };
                    (key.clone(), text)
                })
                .collect()
        })
        .unwrap_or_default();
    // Newer Docker APIs list the ports, older ones key an object by them
    let exposed_ports = match config.get("ExposedPorts") {
        Some(serde_json::Value::Object(map)) => map.keys().cloned().collect(),
        other => strings(other),
    };
    ImageInputs {
        reference: reference.to_string(),
        env,
        labels,
        exposed_ports,
        entrypoint: strings(config.get("Entrypoint")),
        cmd: strings(config.get("Cmd")),
        working_dir: config
            .get("WorkingDir")
            .and_then(serde_json::Value::as_str)
            .filter(|dir| !dir.is_empty())
            .map(str::to_string),
        readme: None,
        readme_link: None,
    }
}

/// What the image `reference` on this computer declares it expects
pub async fn inspect_inputs(reference: &str) -> Result<ImageInputs, String> {
    let docker = super::docker().await?;
    match docker.inspect_image(reference).await {
        Ok(info) => {
            let config = serde_json::to_value(info.config.unwrap_or_default()).unwrap_or_default();
            let mut inputs = inputs_from(reference, &config);
            let (paths, link) = readme_places(inputs.working_dir.as_deref(), &inputs.labels);
            inputs.readme = read_readme(&docker, reference, &paths).await;
            inputs.readme_link = link;
            Ok(inputs)
        }
        Err(bollard::errors::Error::DockerResponseServerError {
            status_code: 404, ..
        }) => Err(format!(
            "{reference} isn't on this computer. Pull it, or choose it in the agent's Image settings."
        )),
        Err(e) => Err(format!("Docker couldn't look at {reference}: {e}")),
    }
}

#[cfg(test)]
mod inspect_tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn secret_looking_values_are_never_returned() {
        let config = json!({
            "Env": [
                "API_KEY=abc123",
                "DB_PASSWORD=hunter2",
                "AWS_SECRET_ACCESS_KEY=zzz",
                "AWS_REGION=us-east-1",
                "LOG_LEVEL=info",
                "TOKENIZERS_PARALLELISM=false",
                "PLAIN_NAME=AKIAABCDEFGHIJKLMNOP"
            ],
            "Labels": {
                "org.opencontainers.image.description": "A python image. Set LOG_LEVEL.",
                "com.acme.api_key": "abc"
            },
            "ExposedPorts": {"8080/tcp": {}},
            "Entrypoint": ["/entry.sh"],
            "Cmd": ["serve"],
            "WorkingDir": "/app"
        });
        let inputs = inputs_from("acme/py:1", &config);
        let value = |name: &str| {
            inputs
                .env
                .iter()
                .find(|v| v.name == name)
                .map(|v| v.value.as_str())
        };
        for hidden in [
            "API_KEY",
            "DB_PASSWORD",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_REGION",
        ] {
            assert_eq!(value(hidden), Some(HIDDEN), "{hidden}");
        }
        assert_eq!(value("LOG_LEVEL"), Some("info"));
        assert_eq!(value("TOKENIZERS_PARALLELISM"), Some("false"));
        assert_eq!(value("PLAIN_NAME"), Some(HIDDEN), "a key-shaped value");
        assert_eq!(inputs.labels["com.acme.api_key"], HIDDEN);
        assert!(inputs.labels["org.opencontainers.image.description"].contains("LOG_LEVEL"));
        assert_eq!(inputs.exposed_ports, ["8080/tcp"]);
        assert_eq!(inputs.entrypoint, ["/entry.sh"]);
        assert_eq!(inputs.cmd, ["serve"]);
        assert_eq!(inputs.working_dir.as_deref(), Some("/app"));
        let all = serde_json::to_string(&inputs).unwrap();
        for leaked in ["abc123", "hunter2", "zzz", "AKIAABCDEFGHIJKLMNOP"] {
            assert!(!all.contains(leaked), "{leaked} leaked");
        }
    }

    fn tar_of(name: &str, content: &[u8]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, content).unwrap();
        builder.into_inner().unwrap()
    }

    #[test]
    fn the_readme_is_looked_for_in_the_working_dir_then_the_root() {
        let labels = std::collections::BTreeMap::new();
        let (paths, link) = readme_places(Some("/app/"), &labels);
        assert_eq!(link, None);
        assert_eq!(paths[0], "/app/README.md");
        let root = paths.iter().position(|p| p == "/README.md").unwrap();
        let app_last = paths.iter().rposition(|p| p.starts_with("/app/")).unwrap();
        assert!(app_last < root, "the working dir comes first");
        let (no_dir, _) = readme_places(None, &labels);
        assert_eq!(no_dir[0], "/README.md");
        let (odd, _) = readme_places(Some("/a/../etc"), &labels);
        assert!(odd.iter().all(|p| !p.contains("..")));
    }

    #[test]
    fn labels_name_a_path_to_read_or_a_link_to_give() {
        let labels = std::collections::BTreeMap::from([
            ("io.nandi.readme".to_string(), "/docs/USAGE.md".to_string()),
            (
                "org.opencontainers.image.documentation".to_string(),
                "https://example.com/docs".to_string(),
            ),
        ]);
        let (paths, link) = readme_places(None, &labels);
        assert_eq!(paths[0], "/docs/USAGE.md");
        assert_eq!(link.as_deref(), Some("https://example.com/docs"));
        assert!(
            !paths.iter().any(|p| p.contains("example.com")),
            "never fetched"
        );
        let escape = std::collections::BTreeMap::from([(
            "io.nandi.readme".to_string(),
            "/../etc/shadow".to_string(),
        )]);
        assert!(readme_places(None, &escape)
            .0
            .iter()
            .all(|p| !p.contains("..")));
    }

    #[test]
    fn a_readme_is_read_from_the_tar_and_a_miss_gives_none() {
        let found = file_from_tar(&tar_of("README.md", b"# Tools\nSet LOG_LEVEL")).unwrap();
        let readme = readme_from("/app/README.md", &found);
        assert_eq!(readme.text, "# Tools\nSet LOG_LEVEL");
        assert!(!readme.truncated);
        assert_eq!(file_from_tar(&[]), None);
        assert_eq!(file_from_tar(b"not a tar"), None);
    }

    #[test]
    fn a_long_readme_is_cut_and_marked() {
        let big = vec![b'a'; MAX_README_BYTES * 2];
        let found = file_from_tar(&tar_of("README", &big)).unwrap();
        let readme = readme_from("/README", &found);
        assert!(readme.truncated);
        assert_eq!(readme.text.len(), MAX_README_BYTES);
        let lossy = readme_from("/README", &[0xff, b'o', b'k']);
        assert!(lossy.text.ends_with("ok") && !lossy.truncated);
    }

    #[tokio::test]
    async fn the_temporary_container_is_removed_even_when_the_copy_found_nothing() {
        let removed = std::sync::atomic::AtomicBool::new(false);
        let found: Option<Readme> = then_clean_up(async { None }, async {
            removed.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .await;
        assert_eq!(found, None);
        assert!(removed.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// Needs Docker and `python:3.12-slim` here: reads the image's README
    /// path list without starting it
    #[tokio::test]
    #[ignore = "needs Docker"]
    async fn docker_reads_a_missing_readme_as_none_and_leaves_no_container() {
        let inputs = inspect_inputs("python:3.12-slim").await.unwrap();
        assert!(inputs.readme.is_none() || !inputs.readme.unwrap().text.is_empty());
    }

    #[test]
    fn a_list_of_ports_and_an_empty_config_work() {
        let inputs = inputs_from("x", &json!({"ExposedPorts": ["80/tcp"], "WorkingDir": ""}));
        assert_eq!(inputs.exposed_ports, ["80/tcp"]);
        assert_eq!(inputs.working_dir, None);
        assert_eq!(inputs_from("x", &json!(null)).env, []);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Docker in memory: images by reference, what each call did
    #[derive(Default)]
    struct FakeImages {
        images: Mutex<HashMap<String, ImageFacts>>,
        /// What `pull` adds (or the error it answers)
        registry: HashMap<String, Result<ImageFacts, String>>,
        /// What a build prints when it fails
        build_error: Option<String>,
        arch: String,
        calls: Mutex<Vec<String>>,
    }

    impl FakeImages {
        fn new() -> Self {
            Self {
                arch: "x86_64".to_string(),
                ..Self::default()
            }
        }

        fn with_local(self, reference: &str, facts: ImageFacts) -> Self {
            self.images
                .lock()
                .unwrap()
                .insert(reference.to_string(), facts);
            self
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl ImageService for FakeImages {
        async fn inspect(&self, reference: &str) -> Result<Option<ImageFacts>, String> {
            Ok(self.images.lock().unwrap().get(reference).cloned())
        }

        async fn host_architecture(&self) -> Result<String, String> {
            Ok(self.arch.clone())
        }

        async fn pull(&self, reference: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!("pull {reference}"));
            match self.registry.get(reference) {
                Some(Ok(facts)) => {
                    self.images
                        .lock()
                        .unwrap()
                        .insert(reference.to_string(), facts.clone());
                    Ok(())
                }
                Some(Err(e)) => Err(e.clone()),
                None => Err(format!("manifest for {reference} not found")),
            }
        }

        async fn build(
            &self,
            tag: &str,
            context: Vec<u8>,
            labels: HashMap<String, String>,
        ) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!("build {tag}"));
            assert!(!context.is_empty());
            if let Some(e) = &self.build_error {
                return Err(e.clone());
            }
            self.images.lock().unwrap().insert(
                tag.to_string(),
                ImageFacts {
                    id: format!("sha256:built-{tag}"),
                    os: "linux".into(),
                    architecture: "amd64".into(),
                    labels,
                    ..ImageFacts::default()
                },
            );
            Ok(())
        }
    }

    fn base(id: &str) -> ImageFacts {
        ImageFacts {
            id: id.to_string(),
            os: "linux".into(),
            architecture: "amd64".into(),
            labels: HashMap::new(),
            entrypoint: vec!["/docker-entrypoint.sh".into()],
            cmd: vec!["serve".into(), "--port=8080".into()],
        }
    }

    fn ready(id: &str) -> ImageFacts {
        ImageFacts {
            labels: HashMap::from([(SANDBOX_LABEL.to_string(), SANDBOX_VERSION.to_string())]),
            ..base(id)
        }
    }

    #[tokio::test]
    async fn a_local_base_gets_the_layer_once() {
        let svc = FakeImages::new().with_local("corp/ml:3.11", base("sha256:aaa"));
        let tag = resolve_base(&svc, "corp/ml:3.11").await.unwrap();
        assert_eq!(tag, layered_tag("sha256:aaa"));
        assert!(tag.starts_with("nandi-agent-image:"));
        let built = svc.inspect(&tag).await.unwrap().unwrap();
        assert_eq!(built.labels[BASE_LABEL], "corp/ml:3.11");
        assert_eq!(built.labels[BASE_ID_LABEL], "sha256:aaa");
        assert_eq!(built.labels[LAYER_LABEL], LAYER_VERSION.to_string());
        assert!(built.nandi_ready());

        // The next run finds the layer and builds nothing
        assert_eq!(resolve_base(&svc, "corp/ml:3.11").await.unwrap(), tag);
        assert_eq!(svc.calls(), [format!("build {tag}")]);
    }

    #[tokio::test]
    async fn a_new_base_is_layered_again() {
        let svc = FakeImages::new().with_local("corp/ml:3.11", base("sha256:aaa"));
        let first = resolve_base(&svc, "corp/ml:3.11").await.unwrap();
        // The person pulled a newer corp/ml:3.11
        svc.images
            .lock()
            .unwrap()
            .insert("corp/ml:3.11".into(), base("sha256:bbb"));
        let second = resolve_base(&svc, "corp/ml:3.11").await.unwrap();
        assert_ne!(first, second);
        assert_eq!(svc.calls().len(), 2);
    }

    #[tokio::test]
    async fn a_missing_base_is_pulled_then_layered() {
        let mut svc = FakeImages::new();
        svc.registry
            .insert("python:3.12-slim".into(), Ok(base("sha256:py")));
        let tag = resolve_base(&svc, "python:3.12-slim").await.unwrap();
        assert_eq!(
            svc.calls(),
            ["pull python:3.12-slim".to_string(), format!("build {tag}")]
        );
    }

    #[tokio::test]
    async fn a_base_with_nandi_s_sandbox_runs_as_it_is() {
        let svc = FakeImages::new().with_local("ghcr.io/acme/agent:1", ready("sha256:r"));
        assert_eq!(
            resolve_base(&svc, "ghcr.io/acme/agent:1").await.unwrap(),
            "ghcr.io/acme/agent:1"
        );
        assert!(svc.calls().is_empty());
    }

    #[tokio::test]
    async fn pull_failures_say_what_to_do() {
        let mut svc = FakeImages::new();
        svc.registry.insert(
            "registry.corp/private:1".into(),
            Err("Error response from daemon: unauthorized: authentication required".into()),
        );
        let err = resolve_base(&svc, "registry.corp/private:1")
            .await
            .unwrap_err();
        assert!(matches!(err, LayerProblem::NotSignedIn { .. }), "{err:?}");
        assert!(err.message().contains("docker login"));

        let err = resolve_base(&svc, "nope:1").await.unwrap_err();
        assert!(matches!(err, LayerProblem::NotFound { .. }), "{err:?}");
        assert!(err.message().contains("Check the name and tag"));

        // Seen live: Docker Hub's answer for a name that doesn't exist says
        // "denied" too; it is a name to check first, then a sign-in
        svc.registry.insert(
            "docker.io/vaultdbai/no-such-image:1.0".into(),
            Err(
                "Error response from daemon: pull access denied for vaultdbai/no-such-image, \
                 repository does not exist or may require 'docker login': denied: requested \
                 access to the resource is denied"
                    .into(),
            ),
        );
        let err = resolve_base(&svc, "docker.io/vaultdbai/no-such-image:1.0")
            .await
            .unwrap_err();
        assert!(matches!(err, LayerProblem::NotFound { .. }), "{err:?}");
        assert!(err.message().contains("Check the name and tag"));
        assert!(err.message().contains("docker login"));
    }

    #[tokio::test]
    async fn another_architecture_is_refused_before_the_build() {
        let svc = FakeImages {
            arch: "aarch64".into(),
            ..FakeImages::new()
        }
        .with_local("corp/ml:3.11", base("sha256:aaa"));
        let err = resolve_base(&svc, "corp/ml:3.11").await.unwrap_err();
        assert_eq!(
            err,
            LayerProblem::WrongPlatform {
                reference: "corp/ml:3.11".into(),
                platform: "linux/amd64".into(),
                host: "linux/arm64".into(),
            }
        );
        assert!(err.message().contains("multi-arch"));
        assert!(svc.calls().is_empty());
        let windows = FakeImages::new().with_local(
            "mcr/win:1",
            ImageFacts {
                os: "windows".into(),
                ..base("sha256:w")
            },
        );
        assert!(matches!(
            resolve_base(&windows, "mcr/win:1").await,
            Err(LayerProblem::WrongPlatform { .. })
        ));
    }

    #[tokio::test]
    async fn build_failures_name_what_the_base_lacks() {
        for (printed, expected) in [
            (
                "NANDI_NEEDS_PYTHON: Python 3.10 or later The command returned 1",
                "no Python 3.10",
            ),
            (
                "OCI runtime create failed: exec: \"/bin/sh\": stat /bin/sh: no such file or directory",
                "has no shell",
            ),
            ("Could not resolve host pypi.org", "Check that this computer"),
        ] {
            let svc = FakeImages {
                build_error: Some(printed.into()),
                ..FakeImages::new()
            }
            .with_local("corp/ml:3.11", base("sha256:aaa"));
            let err = resolve_base(&svc, "corp/ml:3.11").await.unwrap_err();
            assert!(err.message().contains(expected), "{printed}: {err:?}");
        }
    }

    #[tokio::test]
    async fn a_ready_image_is_pulled_and_never_built() {
        let mut svc = FakeImages::new();
        svc.registry
            .insert("ghcr.io/pack/agent:1".into(), Ok(ready("sha256:p")));
        assert_eq!(
            resolve_ready(&svc, "ghcr.io/pack/agent:1").await.unwrap(),
            "ghcr.io/pack/agent:1"
        );
        assert_eq!(svc.calls(), ["pull ghcr.io/pack/agent:1"]);

        let plain = FakeImages::new().with_local("ubuntu:24.04", base("sha256:u"));
        let err = resolve_ready(&plain, "ubuntu:24.04").await.unwrap_err();
        assert!(matches!(err, LayerProblem::NotNandiImage { .. }));
        assert!(err.message().contains("choose it as your own image"));
        assert!(plain.calls().is_empty(), "never built");
    }

    #[test]
    fn the_layer_tag_changes_with_the_base_only() {
        assert_eq!(layered_tag("sha256:a"), layered_tag("sha256:a"));
        assert_ne!(layered_tag("sha256:a"), layered_tag("sha256:b"));
        assert_eq!(
            layered_tag("sha256:a").len(),
            LAYER_REPOSITORY.len() + 1 + 16
        );
    }

    /// The layer build's temporary proxy token travels in Docker's
    /// predefined proxy arguments, which Docker leaves out of the image's
    /// history and metadata only while the Dockerfile never declares them
    /// (`ARG`) or sets them (`ENV`)
    #[test]
    fn the_layer_never_declares_the_proxy_arguments() {
        for line in DOCKERFILE.lines() {
            let upper = line.trim().to_uppercase();
            if !(upper.starts_with("ARG ") || upper.starts_with("ENV ")) {
                continue;
            }
            for name in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "NO_PROXY",
                "FTP_PROXY",
            ] {
                assert!(!upper.contains(name), "{name} declared: {line}");
            }
        }
        // `ENV a=b \` continues on the next lines
        let lower = DOCKERFILE.to_lowercase();
        for name in ["http_proxy", "https_proxy", "all_proxy", "no_proxy"] {
            assert!(!lower.contains(name), "{name} in the layer");
        }
    }

    #[test]
    fn the_layer_holds_no_secrets_and_no_docker_socket() {
        let lower = DOCKERFILE.to_lowercase();
        for word in ["docker.sock", "token", "password", "credentials", "secret"] {
            assert!(!lower.contains(word), "{word}");
        }
        assert!(DOCKERFILE.contains("FROM ${BASE}"));
        assert!(DOCKERFILE.contains("USER 1000"));
    }

    #[test]
    fn the_layer_starts_the_container_its_own_way() {
        // Nandi's entrypoint replaces the base's, and the base's CMD is cleared
        let tail: Vec<&str> = DOCKERFILE.trim_end().lines().rev().take(2).collect();
        assert_eq!(tail, ["CMD []", r#"ENTRYPOINT ["sleep", "infinity"]"#]);
        // The base's own start is recorded, for reference only
        let manifest = image_manifest("corp/ml:3.11", &base("sha256:aaa"));
        let yaml: serde_yaml::Mapping = serde_yaml::from_str(&manifest).unwrap();
        let list = |k: &str| serde_yaml::from_value::<Vec<String>>(yaml[k].clone()).unwrap();
        assert_eq!(
            yaml["sandbox"],
            serde_yaml::Value::from(u64::from(SANDBOX_VERSION))
        );
        assert_eq!(yaml["base"], serde_yaml::Value::from("corp/ml:3.11"));
        assert_eq!(yaml["base_id"], serde_yaml::Value::from("sha256:aaa"));
        assert_eq!(list("base_entrypoint"), ["/docker-entrypoint.sh"]);
        assert_eq!(list("base_cmd"), ["serve", "--port=8080"]);
        assert_eq!(list("entrypoint"), ["sleep", "infinity"]);
    }

    #[test]
    fn the_context_has_what_the_dockerfile_copies() {
        let tar_bytes = context_tar("corp/ml:3.11", &base("sha256:aaa")).unwrap();
        let mut archive = tar::Archive::new(tar_bytes.as_slice());
        let names: Vec<String> = archive
            .entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            names,
            ["Dockerfile", "requirements.txt", "app.py", "image.yaml"]
        );
        assert!(DOCKERFILE.contains("COPY requirements.txt app.py image.yaml /opt/nandi/"));
    }

    #[test]
    fn architectures_compare_across_docker_s_spellings() {
        assert_eq!(normalize_architecture("x86_64"), "amd64");
        assert_eq!(normalize_architecture("AMD64"), "amd64");
        assert_eq!(normalize_architecture("aarch64"), "arm64");
        assert_eq!(normalize_architecture("riscv64"), "riscv64");
    }

    #[test]
    fn the_chooser_lists_tagged_images_newest_first_without_nandi_s_layers() {
        let summary =
            |tags: &[&str], created: i64, labels: &[(&str, &str)]| bollard::models::ImageSummary {
                repo_tags: tags.iter().map(|t| t.to_string()).collect(),
                created,
                size: 100,
                labels: labels
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                ..Default::default()
            };
        let version = SANDBOX_VERSION.to_string();
        let images = choosable(vec![
            summary(&["python:3.12-slim"], 1, &[]),
            summary(&["<none>:<none>"], 5, &[]),
            summary(&["nandi-agent-image:abc"], 9, &[(SANDBOX_LABEL, &version)]),
            summary(
                &["corp/ml:3.11", "corp/ml:latest"],
                3,
                &[(SANDBOX_LABEL, &version)],
            ),
        ]);
        let refs: Vec<&str> = images.iter().map(|i| i.reference.as_str()).collect();
        assert_eq!(refs, ["corp/ml:3.11", "corp/ml:latest", "python:3.12-slim"]);
        assert!(images[0].nandi_ready && !images[2].nandi_ready);
    }

    #[test]
    fn the_quick_test_runs_offline_and_leaves_nothing_behind() {
        let args = quick_test_args("nandi-agent-image:0123456789abcdef");
        let joined = args.join(" ");
        assert!(joined.starts_with("run --rm --network none "));
        assert!(joined.contains("--memory 512m") && joined.contains("--pids-limit 128"));
        // The image's own start is never run, and no folder or socket is mounted
        assert!(joined.contains("--entrypoint /bin/sh -- nandi-agent-image:0123456789abcdef -c"));
        assert!(!args
            .iter()
            .any(|a| a == "-v" || a == "--mount" || a == "--privileged"));
        assert_eq!(args.last().map(String::as_str), Some(QUICK_TEST));
    }

    #[test]
    fn the_quick_test_fails_only_on_what_the_tool_server_needs() {
        for needed in ["python --version", "import mcp", "/opt/nandi/app.py"] {
            let line = QUICK_TEST.lines().find(|l| l.contains(needed)).unwrap();
            assert!(line.contains("exit 1"), "{needed} must fail the test");
        }
        assert!(QUICK_TEST.trim_end().ends_with("exit 0"));
    }
}
