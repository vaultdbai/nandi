//! The agent entity: `.nandi/agents/<id>/agent.md` (frontmatter + system
//! prompt) and the optional `instructions.md` (persistent user
//! instructions appended to it).
//!
//! ```markdown
//! ---
//! name: Research Agent
//! description: Finds papers
//! model: deepseek:deepseek-flash   # omitted: settings.yaml default_model
//! image: acme/tools:1.4               # a ready Nandi image; omitted: the default runtime image
//! base_image: corp/python-ml:3.11     # or your own image: Nandi adds its layer on top
//! memory_mb: 2048
//! cpu: 1.5
//! shell_timeout_s: 300           # omitted: 30
//! ports: [3000]                  # container ports shown on 127.0.0.1
//! env: {DEVELOPMENT: "true"}     # plain values; secrets go in the Lock box
//! allowed-tools: [shell, read_file]
//! requires_approval: [shell]
//! serves: [{name: find-papers, description: Finds papers on a topic}]
//! provides: [code-review.python]   # shorthand: bare serves entries
//! accepts_delegation: true
//! ---
//!
//! You are a research agent…
//! ```
//!
//! Unknown frontmatter keys are kept and written back, so saving an agent
//! never drops what a newer app version (or the user) put there.

use std::collections::BTreeMap;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::capability::{
    AwsPolicy, CapabilitySet, NetworkPolicy, PilotOptions, ServesCapability, ToolPolicy,
};
use super::{
    check_len, has_conflict_markers, AgentId, DomainError, DomainResult, PilotRef, WorkflowId,
    CONFLICT_MARKERS,
};

/// The frontmatter key that holds the file's format version. The repos
/// layer reads and writes it; the agent never keeps it.
pub const FORMAT_VERSION_KEY: &str = "format_version";
pub const MAX_NAME_CHARS: usize = 200;
pub const MAX_DESCRIPTION_CHARS: usize = 2_000;
pub const MAX_INSTRUCTIONS_CHARS: usize = 200_000;

/// agent.md frontmatter a marketplace publisher may set to describe where
/// an agent came from. A fork drops them: it's the user's own agent.
const SOURCE_METADATA_KEYS: [&str; 8] = [
    "source",
    "publisher",
    "repo",
    "version",
    "signature",
    "marketplace",
    "min_nandi_version",
    "tags",
];

// ---------------------------------------------------------------------------
// Value objects
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    DeepSeek,
    Anthropic,
    OpenAi,
    Ollama,
}

impl Provider {
    pub const ALL: [Provider; 4] = [Self::DeepSeek, Self::Anthropic, Self::OpenAi, Self::Ollama];

    /// The prefix in `<prefix>:<model>` strings and `provider:` keys
    pub fn prefix(self) -> &'static str {
        match self {
            Self::DeepSeek => "deepseek",
            Self::Anthropic => "claude",
            Self::OpenAi => "gpt",
            Self::Ollama => "ollama",
        }
    }

    pub fn from_prefix(prefix: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.prefix() == prefix)
    }
}

/// An LLM: `deepseek:deepseek-flash` in agent.md, or
/// `{provider: deepseek, name: deepseek-flash}` in settings.yaml.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModelRef {
    provider: Provider,
    name: String,
}

impl ModelRef {
    pub fn new(provider: Provider, name: impl Into<String>) -> DomainResult<Self> {
        let name = name.into().trim().to_string();
        if name.is_empty() || name.chars().any(char::is_whitespace) {
            return Err(DomainError::invalid(
                "model",
                "name",
                format!("'{name}' must be a non-empty name without spaces"),
            ));
        }
        Ok(Self { provider, name })
    }

    /// Parses `<provider>:<model>`, e.g. `claude:claude-sonnet-5`.
    pub fn parse(value: &str) -> DomainResult<Self> {
        let (prefix, name) = value.trim().split_once(':').ok_or_else(|| {
            DomainError::invalid(
                "model",
                "value",
                format!("'{value}' should be '<provider>:<model>', e.g. 'claude:claude-sonnet-5'"),
            )
        })?;
        Self::new(Self::provider(prefix)?, name)
    }

    fn provider(prefix: &str) -> DomainResult<Provider> {
        Provider::from_prefix(prefix.trim()).ok_or_else(|| {
            DomainError::invalid(
                "model",
                "provider",
                format!("'{prefix}' is unknown: use 'deepseek', 'claude', 'gpt', or 'ollama'"),
            )
        })
    }

    pub fn provider_kind(&self) -> Provider {
        self.provider
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for ModelRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.provider.prefix(), self.name)
    }
}

/// Serialized as `<provider>:<model>`; also reads the mapping form.
impl Serialize for ModelRef {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ModelRef {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Form {
            Text(String),
            Mapping { provider: String, name: String },
        }
        let parsed = match Form::deserialize(deserializer)? {
            Form::Text(text) => Self::parse(&text),
            Form::Mapping { provider, name } => {
                Self::provider(&provider).and_then(|p| Self::new(p, name))
            }
        };
        parsed.map_err(serde::de::Error::custom)
    }
}

/// The mapping form, for settings.yaml.
pub mod model_ref_mapping {
    use super::ModelRef;
    use serde::ser::SerializeMap;

    pub fn serialize<S: serde::Serializer>(model: &ModelRef, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(2))?;
        map.serialize_entry("provider", model.provider.prefix())?;
        map.serialize_entry("name", &model.name)?;
        map.end()
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ModelRef, D::Error> {
        serde::Deserialize::deserialize(d)
    }
}

/// Where the agent's tools run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContainerSpec {
    /// `image:`, a ready image that already carries Nandi's sandbox (a
    /// pack's). Pulled when missing, never built. `None` with no
    /// `base_image`: the default runtime image
    image: Option<String>,
    /// `base_image:`, the person's own image: Nandi builds its layer on
    /// top of it on this machine (`services::images::layer`)
    base_image: Option<String>,
    memory_mb: Option<u32>,
    cpu: Option<f32>,
    /// How long one `shell` call may run; `None` is the runtime's 30s
    shell_timeout_s: Option<u32>,
    /// `ports:`, container ports Nandi publishes on the host's 127.0.0.1
    /// (a dev server on 3000). Each gets a free host port
    ports: Vec<u16>,
    /// `env:`, plain (non-secret) variables for the container, checked by
    /// [`container_env`]
    env: BTreeMap<String, String>,
}

/// How many environment variables one agent may set
pub const MAX_ENV_VARS: usize = 32;
/// The longest environment variable value, in characters
pub const MAX_ENV_VALUE_CHARS: usize = 1_024;
/// The longest environment variable name, in characters
pub const MAX_ENV_NAME_CHARS: usize = 128;

/// Variables Nandi sets in the container itself (`runtime.rs`,
/// `egress::proxy_env`), matched without regard to case. `NANDI_*` and
/// `AWS_*` are refused by prefix.
const NANDI_OWNED_ENV: &[&str] = &[
    "HOME",
    "USER",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
];

/// Variables that decide which program the container or its shell runs, or
/// where Docker or a coding agent looks for its setup. Nandi manages these.
const MANAGED_ENV: &[&str] = &[
    "PATH",
    "BASH_ENV",
    "ENV",
    "SHELL",
    "NODE_OPTIONS",
    "NODE_PATH",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "PYTHONHOME",
];

/// Prefixes of the same kind: Docker, the dynamic linker, the coding agents
const MANAGED_ENV_PREFIXES: &[&str] = &["DOCKER_", "LD_", "DYLD_", "CLAUDE_", "CODEX_"];

/// Variables that point a client at its own certificate authorities or turn
/// certificate checks off. The egress proxy's tunnel and the sandbox image
/// rely on the system's, so setting these breaks every HTTPS call. Nandi
/// sets several itself for the company CA (`egress::company_ca`).
const TLS_ENV: &[&str] = &[
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
    "NODE_EXTRA_CA_CERTS",
    "NODE_TLS_REJECT_UNAUTHORIZED",
    "PIP_CERT",
    "GIT_SSL_CAINFO",
];

/// Prefixes of cloud and model-provider variables: credentials, or routing
/// that would bypass Nandi's egress proxy
const REFUSED_ENV_PREFIXES: &[&str] = &[
    "NANDI_",
    "AWS_",
    "AZURE_",
    "ANTHROPIC_",
    "OPENAI_",
    "GEMINI_",
    "GOOGLE_API",
    "DEEPSEEK_",
    "MISTRAL_",
    "COHERE_",
    "GROQ_",
    "LITELLM_",
];

/// Whole `_`-separated name parts that mark a secret: `DB_PASSWORD`,
/// `GITHUB_PAT`, `SENTRY_DSN`. Whole parts, so `AUTHOR` and `PATH` pass.
const SECRET_ENV_PARTS: &[&str] = &[
    "KEYS",
    "SECRETS",
    "PASSWORD",
    "PASSWD",
    "PASS",
    "PAT",
    "AUTH",
    "DSN",
    "BEARER",
    "COOKIE",
    "COOKIES",
    "SESSION",
    "CREDENTIAL",
    "CREDENTIALS",
    "APIKEY",
];

/// Whether a name looks like it holds a secret: a secret part, `KEY` at the
/// end, or `TOKEN` or `SECRET` anywhere (`GITHUBTOKEN`). Words that only
/// contain them, like `TOKENIZERS_PARALLELISM`, are not secrets.
pub(crate) fn secret_like_name(upper: &str) -> bool {
    let name = upper.replace("TOKENIZ", "");
    name.split('_').any(|part| SECRET_ENV_PARTS.contains(&part))
        || name.ends_with("KEY")
        || name.contains("TOKEN")
        || name.contains("SECRET")
}

/// Whether a value looks like a secret whatever its name: a well-known key
/// prefix, a private key, or a URL with a password (`://user:pass@host`)
pub(crate) fn secret_like_value(value: &str) -> bool {
    let value = value.trim();
    let aws_id = (value.starts_with("AKIA") || value.starts_with("ASIA"))
        && value.len() == 20
        && value
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    let slack = value.starts_with("xox")
        && value.chars().nth(3).is_some_and(|c| "bparso".contains(c))
        && value.contains('-');
    let url_password = value.split_once("://").is_some_and(|(_, rest)| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        authority
            .rsplit_once('@')
            .is_some_and(|(userinfo, _)| userinfo.contains(':'))
    });
    aws_id
        || slack
        || url_password
        || ["sk-", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"]
            .iter()
            .any(|prefix| value.starts_with(prefix))
        || value.contains("-----BEGIN")
}

/// `env:` checked: names `[A-Z_][A-Z0-9_]*`, at most [`MAX_ENV_VARS`],
/// values single-line text of at most [`MAX_ENV_VALUE_CHARS`]. Refuses what
/// looks like a secret, by name or by value (those belong in the Lock box,
/// which adds a key to one request and never puts it in a container; env
/// values are plain text in agent.md, which may be committed and pushed),
/// what Nandi sets itself, and TLS settings that break the egress proxy.
pub fn container_env(env: BTreeMap<String, String>) -> DomainResult<BTreeMap<String, String>> {
    let invalid = |reason: String| Err(DomainError::invalid("container", "env", reason));
    if env.len() > MAX_ENV_VARS {
        return invalid(format!("may set at most {MAX_ENV_VARS} variables"));
    }
    for (name, value) in &env {
        let upper = name.to_ascii_uppercase();
        if NANDI_OWNED_ENV.contains(&upper.as_str())
            || REFUSED_ENV_PREFIXES.iter().any(|p| upper.starts_with(p))
        {
            return invalid(format!(
                "{name} is set by Nandi or reaches a cloud or model provider, so an agent can't override it. \
                 Keys and tokens belong in the Lock box"
            ));
        }
        if MANAGED_ENV.contains(&upper.as_str())
            || MANAGED_ENV_PREFIXES.iter().any(|p| upper.starts_with(p))
        {
            return invalid(format!(
                "{name} is a variable Nandi manages: it decides which programs run in the container or how Docker and the coding agents start, so an agent can't set it"
            ));
        }
        if TLS_ENV.contains(&upper.as_str()) {
            return invalid(format!(
                "{name} changes which certificates the container trusts, which would break its HTTPS calls through Nandi's egress proxy, so it can't be set"
            ));
        }
        if secret_like_name(&upper) {
            return invalid(format!(
                "{name} looks like a secret, and env values are plain text in agent.md. \
                 Put it in the Lock box instead"
            ));
        }
        let mut chars = name.chars();
        let valid_name = name.len() <= MAX_ENV_NAME_CHARS
            && chars
                .next()
                .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
            && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !valid_name {
            return invalid(format!(
                "'{name}' is not a variable name: use capitals, digits and _, not starting with a digit"
            ));
        }
        if value.chars().count() > MAX_ENV_VALUE_CHARS {
            return invalid(format!(
                "{name} is longer than {MAX_ENV_VALUE_CHARS} characters"
            ));
        }
        if value.contains(['\n', '\r', '\0']) {
            return invalid(format!("{name} must be a single line of text"));
        }
        if secret_like_value(value) {
            return invalid(format!(
                "the value of {name} looks like a key, token or password, and env values are plain text in agent.md. \
                 Put it in the Lock box instead"
            ));
        }
    }
    Ok(env)
}

/// The longest `shell_timeout_s` agent.md may ask for
pub const MAX_SHELL_TIMEOUT_S: u32 = 3_600;
/// How many container ports one agent may publish
pub const MAX_PORTS: usize = 5;

/// `ports:` checked: each 1 to 65535, no duplicates, at most [`MAX_PORTS`]
pub fn container_ports(ports: Vec<u32>) -> DomainResult<Vec<u16>> {
    let invalid = |reason: String| Err(DomainError::invalid("container", "ports", reason));
    if ports.len() > MAX_PORTS {
        return invalid(format!("may list at most {MAX_PORTS} ports"));
    }
    let mut checked: Vec<u16> = Vec::with_capacity(ports.len());
    for port in ports {
        let Some(port) = u16::try_from(port).ok().filter(|p| *p > 0) else {
            return invalid(format!("{port} is not a port (1 to 65535)"));
        };
        if checked.contains(&port) {
            return invalid(format!("lists {port} twice"));
        }
        checked.push(port);
    }
    Ok(checked)
}

/// A Docker image reference as agent.md may name it: `name[:tag]` or
/// `name@sha256:<64 hex>`, with an optional registry host
/// (`registry.corp:5000/team/tools:1.4`). Trimmed; empty is `None`. Only
/// the characters a reference can hold, and never a leading `-`, since the
/// host's `docker pull` gets it as an argument.
pub fn image_ref(field: &'static str, value: Option<String>) -> DomainResult<Option<String>> {
    let Some(value) = value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
    else {
        return Ok(None);
    };
    let invalid = |reason: &str| Err(DomainError::invalid("container", field, reason));
    if value.len() > 255 {
        return invalid("must be at most 255 characters");
    }
    if value.chars().any(char::is_whitespace) {
        return invalid("must not contain spaces");
    }
    if value.starts_with(['-', '.', '/', ':', '@']) || value.ends_with(['/', ':', '@']) {
        return invalid("is not an image reference, e.g. registry.corp/team/tools:1.4");
    }
    if !value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-/:@".contains(c))
    {
        return invalid("may hold only letters, digits and . _ - / : @");
    }
    let (name, digest) = match value.split_once('@') {
        Some((name, digest)) => (name, Some(digest)),
        None => (value.as_str(), None),
    };
    if let Some(digest) = digest {
        let hex = digest.strip_prefix("sha256:").unwrap_or("");
        if hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return invalid("has a digest that isn't sha256:<64 hex digits>");
        }
    }
    // The repository path is lowercase; a tag (after the last `:` past the
    // last `/`) may hold capitals, and so may a registry host
    let path = match name.rsplit_once(':') {
        Some((path, tag)) if !tag.contains('/') => path,
        _ => name,
    };
    let repository = match path.split_once('/') {
        Some((host, rest)) if host.contains(['.', ':']) || host == "localhost" => rest,
        _ => path,
    };
    if repository.chars().any(|c| c.is_ascii_uppercase()) {
        return invalid("must use a lowercase image name");
    }
    Ok(Some(value))
}

impl ContainerSpec {
    pub fn new(
        image: Option<String>,
        base_image: Option<String>,
        memory_mb: Option<u32>,
        cpu: Option<f32>,
        shell_timeout_s: Option<u32>,
        ports: Vec<u32>,
        env: BTreeMap<String, String>,
    ) -> DomainResult<Self> {
        let ports = container_ports(ports)?;
        let env = container_env(env)?;
        let image = image_ref("image", image)?;
        let base_image = image_ref("base_image", base_image)?;
        if image.is_some() && base_image.is_some() {
            return Err(DomainError::invalid(
                "container",
                "base_image",
                "choose either image (a ready Nandi image) or base_image (your own image), not both",
            ));
        }
        if memory_mb.is_some_and(|m| !(16..=1_048_576).contains(&m)) {
            return Err(DomainError::invalid(
                "container",
                "memory_mb",
                "must be between 16 and 1048576",
            ));
        }
        if cpu.is_some_and(|c| !c.is_finite() || c <= 0.0 || c > 256.0) {
            return Err(DomainError::invalid(
                "container",
                "cpu",
                "must be more than 0 and at most 256",
            ));
        }
        if shell_timeout_s.is_some_and(|s| !(1..=MAX_SHELL_TIMEOUT_S).contains(&s)) {
            return Err(DomainError::invalid(
                "container",
                "shell_timeout_s",
                format!("must be between 1 and {MAX_SHELL_TIMEOUT_S}"),
            ));
        }
        Ok(Self {
            image,
            base_image,
            memory_mb,
            cpu,
            shell_timeout_s,
            ports,
            env,
        })
    }

    pub fn ports(&self) -> &[u16] {
        &self.ports
    }

    /// The agent's own plain variables, NAME to value
    pub fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    pub fn image(&self) -> Option<&str> {
        self.image.as_deref()
    }

    pub fn base_image(&self) -> Option<&str> {
        self.base_image.as_deref()
    }

    pub fn memory_mb(&self) -> Option<u32> {
        self.memory_mb
    }

    pub fn cpu(&self) -> Option<f32> {
        self.cpu
    }

    pub fn shell_timeout_s(&self) -> Option<u32> {
        self.shell_timeout_s
    }
}

/// What runs the agent's turns: Nandi's own loop, or a CLI harness over ACP
/// (`runtime:` in agent.md; absent is `native`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum AgentRuntimeKind {
    #[default]
    Native,
    ClaudeCode,
    Codex,
    GeminiCli,
    /// A registered ACP executable, `custom:<id>`
    Custom(String),
}

impl AgentRuntimeKind {
    pub fn parse(value: &str) -> DomainResult<Self> {
        let value = value.trim();
        Ok(match value {
            "" | "native" => Self::Native,
            "claude-code" | "claude_code" => Self::ClaudeCode,
            "codex" => Self::Codex,
            "gemini-cli" | "gemini_cli" | "gemini" => Self::GeminiCli,
            other => match other.strip_prefix("custom:").map(str::trim) {
                Some(id)
                    if !id.is_empty()
                        && id
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) =>
                {
                    Self::Custom(id.to_string())
                }
                _ => {
                    return Err(DomainError::invalid(
                        "agent",
                        "runtime",
                        format!(
                            "'{other}' is unknown: use native, claude-code, codex, gemini-cli, or custom:<id>"
                        ),
                    ))
                }
            },
        })
    }

    /// As written in agent.md
    pub fn as_str(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Native => "native".into(),
            Self::ClaudeCode => "claude-code".into(),
            Self::Codex => "codex".into(),
            Self::GeminiCli => "gemini-cli".into(),
            Self::Custom(id) => format!("custom:{id}").into(),
        }
    }

    pub fn is_native(&self) -> bool {
        *self == Self::Native
    }
}

/// `runtime_config:` in agent.md: settings for a harness runtime. Unknown
/// keys are kept, like the frontmatter's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeConfig {
    /// The harness's model ID (e.g. `sonnet`, a Bedrock model or inference
    /// profile ID); `None`: the harness default
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// `bedrock` routes the session to Bedrock with the user's AWS identity
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// `litellm`: through the LiteLLM gateway (third-party Bedrock models)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "aws-profile")]
    pub aws_profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "aws-region")]
    pub aws_region: Option<String>,
    /// `native`: run in Nandi's own loop when the harness can't start.
    /// Off by default: falling back would silently change the provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

impl RuntimeConfig {
    fn check(&self) -> DomainResult<()> {
        let id_like = |field: &'static str, value: &Option<String>| match value {
            Some(v) if v.trim().is_empty() || v.chars().any(char::is_whitespace) => {
                Err(DomainError::invalid(
                    "runtime_config",
                    field,
                    "must be a non-empty value without spaces",
                ))
            }
            _ => Ok(()),
        };
        id_like("model", &self.model)?;
        id_like("aws_profile", &self.aws_profile)?;
        id_like("aws_region", &self.aws_region)?;
        if let Some(gateway) = &self.gateway {
            if gateway != "litellm" {
                return Err(DomainError::invalid(
                    "runtime_config",
                    "gateway",
                    format!("'{gateway}' is unknown: use litellm"),
                ));
            }
        }
        if let Some(fallback) = &self.fallback {
            if fallback != "native" {
                return Err(DomainError::invalid(
                    "runtime_config",
                    "fallback",
                    format!("'{fallback}' is unknown: use native"),
                ));
            }
        }
        Ok(())
    }

    pub fn falls_back_to_native(&self) -> bool {
        self.fallback.as_deref() == Some("native")
    }
}

// ---------------------------------------------------------------------------
// Entity
// ---------------------------------------------------------------------------

/// Everything needed to create an agent. `Agent::new` validates it.
#[derive(Debug, Clone)]
pub struct AgentDraft {
    pub id: AgentId,
    pub name: String,
    pub description: String,
    pub agent_body: String,
    pub instructions: String,
    pub model: Option<ModelRef>,
    pub container: ContainerSpec,
    pub capabilities: CapabilitySet,
}

impl AgentDraft {
    /// A draft with defaults for everything but the ID and name.
    pub fn named(id: AgentId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            description: String::new(),
            agent_body: String::new(),
            instructions: String::new(),
            model: None,
            container: ContainerSpec::default(),
            capabilities: CapabilitySet::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    id: AgentId,
    name: String,
    description: String,
    /// agent.md without frontmatter: the agent's system prompt
    agent_body: String,
    /// instructions.md: persistent instructions from the user
    instructions: String,
    /// `None`: the settings default
    model: Option<ModelRef>,
    container: ContainerSpec,
    capabilities: CapabilitySet,
    /// `runtime:`; `Native` when absent
    runtime: AgentRuntimeKind,
    /// `runtime_config:` (boxed: most agents have none)
    runtime_config: Option<Box<RuntimeConfig>>,
    /// Agent-scoped workflows (`.nandi/agents/<id>/workflows/`), set by the
    /// aggregate
    workflows: Vec<WorkflowId>,
    /// Frontmatter keys this version doesn't know, written back unchanged
    extra: BTreeMap<String, serde_yaml::Value>,
    created_at: SystemTime,
    updated_at: SystemTime,
}

impl Agent {
    pub fn new(draft: AgentDraft) -> DomainResult<Self> {
        let now = SystemTime::now();
        let agent = Self {
            id: draft.id,
            name: draft.name.trim().to_string(),
            description: draft.description.trim().to_string(),
            agent_body: draft.agent_body.trim().to_string(),
            instructions: draft.instructions.trim().to_string(),
            model: draft.model,
            container: draft.container,
            capabilities: draft.capabilities,
            runtime: AgentRuntimeKind::Native,
            runtime_config: None,
            workflows: Vec::new(),
            extra: BTreeMap::new(),
            created_at: now,
            updated_at: now,
        };
        agent.check()?;
        Ok(agent)
    }

    fn label(&self) -> String {
        format!("Agent '{}'", self.id)
    }

    /// What creating or publishing an agent needs beyond what loading one
    /// does: a `description`. Other agents and the Library see only an
    /// agent's name and description until it runs, so it says what the
    /// agent is for and when to use it.
    pub fn check_new(&self) -> DomainResult<()> {
        if self.description.is_empty() {
            return Err(DomainError::invalid(
                self.label(),
                "description",
                "is required: say what the agent is for and when to use it",
            ));
        }
        Ok(())
    }

    fn check(&self) -> DomainResult<()> {
        let label = self.label();
        if self.name.is_empty() {
            return Err(DomainError::invalid(label, "name", "is required"));
        }
        check_len(&label, "name", &self.name, MAX_NAME_CHARS)?;
        check_len(
            &label,
            "description",
            &self.description,
            MAX_DESCRIPTION_CHARS,
        )?;
        check_len(
            &label,
            "skill body",
            &self.agent_body,
            MAX_INSTRUCTIONS_CHARS,
        )?;
        check_len(
            &label,
            "instructions",
            &self.instructions,
            MAX_INSTRUCTIONS_CHARS,
        )?;
        if let Some(config) = &self.runtime_config {
            config.check()?;
        }
        Ok(())
    }

    /// Parses agent.md. The name defaults to the ID. Timestamps are the
    /// epoch until the caller sets them (`with_timestamps`).
    pub fn from_agent_md(id: AgentId, content: &str) -> DomainResult<Self> {
        let what = || format!("agent.md for agent '{id}'");
        if has_conflict_markers(content) {
            return Err(DomainError::parse(what(), CONFLICT_MARKERS));
        }
        let (yaml, body) = split_frontmatter(content).map_err(|e| DomainError::parse(what(), e))?;
        let fm: Frontmatter = match yaml.filter(|y| !y.trim().is_empty()) {
            Some(yaml) => serde_yaml::from_str(yaml).map_err(|e| DomainError::parse(what(), e))?,
            None => Frontmatter::default(),
        };
        if let Some(key) = PILOT_ENTRY_KEYS.iter().find(|k| fm.extra.contains_key(**k)) {
            return Err(DomainError::parse(
                what(),
                format!(
                    "`{key}` belongs under a pilot entry, e.g. `pilots: [{{ id: browser, {key}: ... }}]`, not at the top level"
                ),
            ));
        }
        let mut pilot_options = BTreeMap::new();
        let pilots = fm
            .pilots
            .into_iter()
            .map(|item| match item {
                PilotItem::Id(id) => PilotRef::parse(id),
                PilotItem::Entry(entry) => {
                    let pilot = PilotRef::parse(entry.id)?;
                    let options = PilotOptions {
                        allow: entry.allow,
                        values: entry.values,
                        secrets: entry.secrets,
                    };
                    pilot_options.insert(pilot.as_str().to_string(), options);
                    Ok(pilot)
                }
            })
            .collect::<DomainResult<Vec<_>>>()?;
        let capabilities = CapabilitySet::new(
            ToolPolicy::new(fm.allowed_tools, fm.requires_approval),
            pilots,
            fm.network.unwrap_or_default(),
            fm.aws,
        )?
        .with_delegation(
            fm.serves,
            fm.accepts_delegation.unwrap_or(false),
            fm.max_delegation_concurrent,
        )?
        .with_provides(fm.provides)?
        .with_pilot_options(pilot_options)?;
        let model = fm
            .model
            .filter(|m| !m.trim().is_empty())
            .map(|m| ModelRef::parse(&m))
            .transpose()?;
        let agent = Self {
            name: fm
                .name
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| id.to_string()),
            description: fm.description.unwrap_or_default().trim().to_string(),
            agent_body: body.trim().to_string(),
            instructions: String::new(),
            model,
            container: ContainerSpec::new(
                fm.image,
                fm.base_image,
                fm.memory_mb,
                fm.cpu,
                fm.shell_timeout_s,
                fm.ports,
                env_strings(fm.env)?,
            )?,
            capabilities,
            runtime: fm
                .runtime
                .as_deref()
                .map(AgentRuntimeKind::parse)
                .transpose()?
                .unwrap_or_default(),
            runtime_config: fm.runtime_config.map(Box::new),
            workflows: Vec::new(),
            extra: {
                let mut extra = fm.extra;
                extra.remove(FORMAT_VERSION_KEY);
                extra
            },
            created_at: UNIX_EPOCH,
            updated_at: UNIX_EPOCH,
            id,
        };
        agent.check()?;
        Ok(agent)
    }

    /// agent.md plus the optional instructions.md.
    pub fn from_files(
        id: AgentId,
        agent_md: &str,
        instructions_md: Option<&str>,
    ) -> DomainResult<Self> {
        if instructions_md.is_some_and(has_conflict_markers) {
            return Err(DomainError::parse(
                format!("instructions.md for agent '{id}'"),
                CONFLICT_MARKERS,
            ));
        }
        let mut agent = Self::from_agent_md(id, agent_md)?;
        // Loading isn't a change: set the field without touching timestamps
        agent.instructions = instructions_md.unwrap_or_default().trim().to_string();
        agent.check()?;
        Ok(agent)
    }

    pub fn with_timestamps(mut self, created_at: SystemTime, updated_at: SystemTime) -> Self {
        self.created_at = created_at;
        self.updated_at = updated_at;
        self
    }

    /// A copy owned by the user: a new ID and name, with the marketplace's
    /// source metadata dropped from the frontmatter. Everything else (model,
    /// capabilities, prompt, unknown keys) carries over.
    pub fn forked(&self, id: AgentId, name: &str) -> DomainResult<Self> {
        let mut fork = self.clone();
        fork.id = id;
        fork.name = name.trim().to_string();
        fork.workflows = Vec::new();
        fork.extra
            .retain(|key, _| !SOURCE_METADATA_KEYS.contains(&key.as_str()));
        let now = SystemTime::now();
        (fork.created_at, fork.updated_at) = (now, now);
        fork.check()?;
        Ok(fork)
    }

    pub fn to_agent_md(&self) -> String {
        let tools = self.capabilities.tools();
        let pilots: Vec<PilotItemOut> = self
            .capabilities
            .pilots()
            .iter()
            .map(
                |pilot| match self.capabilities.pilot_options(pilot.as_str()) {
                    Some(options) => PilotItemOut::Entry {
                        id: pilot.as_str(),
                        options,
                    },
                    None => PilotItemOut::Id(pilot.as_str()),
                },
            )
            .collect();
        let fm = FrontmatterOut {
            name: &self.name,
            description: (!self.description.is_empty()).then_some(self.description.as_str()),
            model: self.model.as_ref().map(ToString::to_string),
            image: self.container.image(),
            base_image: self.container.base_image(),
            memory_mb: self.container.memory_mb(),
            cpu: self.container.cpu(),
            shell_timeout_s: self.container.shell_timeout_s(),
            ports: self.container.ports(),
            env: self.container.env(),
            allowed_tools: tools.allowed(),
            requires_approval: tools.declared_approvals(),
            pilots,
            aws: self.capabilities.aws(),
            network: Some(self.capabilities.network()).filter(|n| !n.allow.is_empty()),
            serves: self.capabilities.declared_serves(),
            provides: self.capabilities.provides(),
            accepts_delegation: self.capabilities.accepts_delegation(),
            max_delegation_concurrent: self.capabilities.max_delegation_concurrent(),
            // Absent means native, so a native agent's file doesn't say it
            runtime: (!self.runtime.is_native()).then(|| self.runtime.as_str().into_owned()),
            runtime_config: self.runtime_config.as_deref(),
            extra: &self.extra,
        };
        // Serializing plain data can't fail
        let yaml = serde_yaml::to_string(&fm).unwrap_or_default();
        if self.agent_body.is_empty() {
            format!("---\n{yaml}---\n")
        } else {
            format!("---\n{yaml}---\n\n{}\n", self.agent_body)
        }
    }

    /// instructions.md, or `""` if there are none (the file is then removed).
    pub fn to_instructions_md(&self) -> String {
        if self.instructions.is_empty() {
            String::new()
        } else {
            format!("{}\n", self.instructions)
        }
    }

    // -- Behavior -----------------------------------------------------------

    #[cfg(test)]
    pub fn update_instructions(&mut self, text: &str) -> DomainResult<()> {
        let text = text.trim();
        check_len(&self.label(), "instructions", text, MAX_INSTRUCTIONS_CHARS)?;
        if self.instructions != text {
            self.instructions = text.to_string();
            self.updated_at = SystemTime::now();
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn update_profile(&mut self, name: &str, description: &str) -> DomainResult<()> {
        let previous = (self.name.clone(), self.description.clone());
        self.name = name.trim().to_string();
        self.description = description.trim().to_string();
        if let Err(e) = self.check() {
            (self.name, self.description) = previous;
            return Err(e);
        }
        self.updated_at = SystemTime::now();
        Ok(())
    }

    /// Lets the agent reach `hosts` (`network.allow`), as when a person
    /// always allows a site its browser asked for. `false`: it could already
    pub fn allow_sites(&mut self, hosts: &[String]) -> DomainResult<bool> {
        let added = self.capabilities.allow_hosts(hosts)?;
        if added {
            self.updated_at = SystemTime::now();
        }
        Ok(added)
    }

    /// Lists `pilot` in `pilots:` (Settings › Pilots, or an approved
    /// `request_pilot`). `false`: it was listed already
    pub fn add_pilot(&mut self, pilot: &str) -> DomainResult<bool> {
        let added = self.capabilities.add_pilot(PilotRef::parse(pilot)?);
        if added {
            self.updated_at = SystemTime::now();
        }
        Ok(added)
    }

    /// Takes `pilot` out of `pilots:`, with its options. `false`: it wasn't
    /// listed
    pub fn remove_pilot(&mut self, pilot: &str) -> bool {
        let removed = self.capabilities.remove_pilot(pilot);
        if removed {
            self.updated_at = SystemTime::now();
        }
        removed
    }

    /// Lets the agent's `pilot` type a new secret by `name` (a site secret
    /// the user adds), stored under its keychain entry
    /// ([`super::capability::pilot_secret_ref`]), which is returned
    pub fn add_pilot_secret(
        &mut self,
        pilot: &str,
        name: &str,
    ) -> DomainResult<super::settings::SecretRef> {
        let entry = super::capability::pilot_secret_ref(self.id.as_str(), name)?;
        if self
            .capabilities
            .declare_pilot_secret(pilot, name, entry.clone())?
        {
            self.updated_at = SystemTime::now();
        }
        Ok(entry)
    }

    pub fn runtime(&self) -> &AgentRuntimeKind {
        &self.runtime
    }

    pub fn runtime_config(&self) -> Option<&RuntimeConfig> {
        self.runtime_config.as_deref()
    }

    #[cfg(test)]
    pub fn requires_approval_for(&self, tool: &str) -> bool {
        self.capabilities.tools().requires_approval_for(tool)
    }

    #[cfg(test)]
    pub fn allows_tool(&self, tool: &str) -> bool {
        self.capabilities.tools().allows(tool)
    }

    /// The agent's part of the system prompt: skill body, then instructions.
    pub fn system_prompt(&self) -> String {
        match (self.agent_body.is_empty(), self.instructions.is_empty()) {
            (_, true) => self.agent_body.clone(),
            (true, false) => self.instructions.clone(),
            (false, false) => format!("{}\n\n{}", self.agent_body, self.instructions),
        }
    }

    /// The model to run with: the agent's own, else `default`.
    pub fn effective_model(&self, default: &ModelRef) -> ModelRef {
        self.model.clone().unwrap_or_else(|| default.clone())
    }

    pub(super) fn set_workflows(&mut self, workflows: Vec<WorkflowId>) {
        self.workflows = workflows;
    }

    // -- Accessors ----------------------------------------------------------

    /// agent.md keys Nandi doesn't model, preserved on save (e.g. the turn
    /// policy: `middlewares`, `max_turns`, `memory_disabled`)
    pub fn extra(&self) -> &BTreeMap<String, serde_yaml::Value> {
        &self.extra
    }

    /// `tags:`, the labels policies aim at with `tag:<label>`
    pub fn tags(&self) -> Vec<String> {
        match self.extra.get("tags") {
            Some(serde_yaml::Value::Sequence(items)) => items
                .iter()
                .filter_map(|item| item.as_str())
                .map(|tag| tag.trim().to_string())
                .filter(|tag| !tag.is_empty())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Sets (or with `None` removes) one of those keys
    pub fn set_extra(&mut self, key: &str, value: Option<serde_yaml::Value>) {
        match value {
            Some(value) => {
                self.extra.insert(key.to_string(), value);
            }
            None => {
                self.extra.remove(key);
            }
        }
        self.updated_at = SystemTime::now();
    }

    pub fn id(&self) -> &AgentId {
        &self.id
    }

    /// The connectors its file names (`connectors:`)
    pub fn connector_ids(&self) -> Vec<String> {
        self.extra
            .get("connectors")
            .and_then(serde_yaml::Value::as_sequence)
            .map(|ids| {
                ids.iter()
                    .filter_map(serde_yaml::Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn agent_body(&self) -> &str {
        &self.agent_body
    }

    pub fn instructions(&self) -> &str {
        &self.instructions
    }

    pub fn model(&self) -> Option<&ModelRef> {
        self.model.as_ref()
    }

    pub fn container(&self) -> &ContainerSpec {
        &self.container
    }

    pub fn capabilities(&self) -> &CapabilitySet {
        &self.capabilities
    }

    pub fn workflows(&self) -> &[WorkflowId] {
        &self.workflows
    }

    pub fn created_at(&self) -> SystemTime {
        self.created_at
    }

    pub fn updated_at(&self) -> SystemTime {
        self.updated_at
    }
}

// ---------------------------------------------------------------------------
// agent.md format
// ---------------------------------------------------------------------------

/// A `pilots:` item: its ID, or a mapping with its options
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum PilotItem {
    Id(String),
    Entry(PilotEntry),
}

/// The `PilotEntry` option keys. At the top level of agent.md they would
/// land in `extra` and be silently ignored, so parsing rejects them.
const PILOT_ENTRY_KEYS: [&str; 3] = ["allow", "values", "secrets"];

/// A `pilots:` item written as a mapping (unknown keys are an error, so a
/// typo in `allow` can't quietly ask less)
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PilotEntry {
    id: String,
    #[serde(default)]
    allow: Vec<String>,
    #[serde(default)]
    values: BTreeMap<String, String>,
    #[serde(default)]
    secrets: BTreeMap<String, super::settings::SecretRef>,
}

/// A `pilots:` item as written back: the bare ID unless it has options
#[derive(Serialize)]
#[serde(untagged)]
enum PilotItemOut<'a> {
    Id(&'a str),
    Entry {
        id: &'a str,
        #[serde(flatten)]
        options: &'a PilotOptions,
    },
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Frontmatter {
    name: Option<String>,
    description: Option<String>,
    model: Option<String>,
    image: Option<String>,
    base_image: Option<String>,
    #[serde(alias = "memory-mb")]
    memory_mb: Option<u32>,
    cpu: Option<f32>,
    shell_timeout_s: Option<u32>,
    ports: Vec<u32>,
    env: BTreeMap<String, serde_yaml::Value>,
    #[serde(rename = "allowed-tools", alias = "allowed_tools")]
    allowed_tools: Option<Vec<String>>,
    #[serde(alias = "requires-approval")]
    requires_approval: Option<Vec<String>>,
    pilots: Vec<PilotItem>,
    aws: Option<AwsPolicy>,
    network: Option<NetworkPolicy>,
    serves: Vec<ServesCapability>,
    /// Shorthand: capability IDs served without a description or schema
    provides: Vec<String>,
    #[serde(alias = "accepts-delegation")]
    accepts_delegation: Option<bool>,
    #[serde(alias = "max-delegation-concurrent")]
    max_delegation_concurrent: Option<u32>,
    runtime: Option<String>,
    #[serde(alias = "runtime-config")]
    runtime_config: Option<RuntimeConfig>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_yaml::Value>,
}

/// Every agent.md frontmatter key [`Frontmatter`] reads, with what it means:
/// the schema Studio's prompt shows. `every_frontmatter_key_is_documented`
/// fails when the struct gains a key this list lacks.
pub const AGENT_FRONTMATTER_KEYS: &[(&str, &str)] = &[
    ("name", "display name (defaults to the agent ID)"),
    ("description", "one line on what the agent does"),
    (
        "model",
        "`<provider>:<model>`, e.g. `claude:claude-sonnet-5`; omit to use the default model",
    ),
    (
        "image",
        "a ready container image that already has Nandi's sandbox, e.g. a pack's (default: the Nandi runtime)",
    ),
    (
        "base_image",
        "your own container image, e.g. `registry.corp/python-ml:3.11`; Nandi adds its layer on top. Not with `image`",
    ),
    ("memory_mb", "container memory in MB"),
    ("cpu", "container CPUs"),
    (
        "shell_timeout_s",
        "seconds one `shell` call may run (default 30, at most 3600)",
    ),
    (
        "ports",
        "container ports to open on this computer's 127.0.0.1 only, e.g. `[3000]` for a dev server (at most 5)",
    ),
    (
        "env",
        "plain environment variables for the container, e.g. `{DEVELOPMENT: \"true\"}` (at most 32; no keys, tokens or passwords: those go in the Lock box)",
    ),
    (
        "allowed-tools",
        "list of tool IDs the agent may use (omit: every runtime tool)",
    ),
    (
        "requires_approval",
        "list of tool IDs that wait for the user's approval",
    ),
    (
        "pilots",
        "list of host pilots (OS control, the browser) the agent may use: an ID, or `{id, allow, values, secrets}`",
    ),
    ("aws", "AWS access: `services:` list and optional `region:`"),
    ("network", "internet access: `allow:` list of hosts"),
    (
        "serves",
        "capabilities it offers others: list of `{name, description}`",
    ),
    ("provides", "shorthand: list of capability IDs it serves"),
    (
        "accepts_delegation",
        "true to accept requests addressed to this agent directly",
    ),
    (
        "max_delegation_concurrent",
        "how many delegated tasks it runs at once",
    ),
    (
        "runtime",
        "where the model runs: `native` (Nandi itself, the default), `claude-code`, `codex`, `gemini-cli`",
    ),
    (
        "runtime_config",
        "settings for a CLI runtime, e.g. `model:` for that CLI",
    ),
    (
        "connectors",
        "list of installed connector IDs whose tools the agent gets, e.g. `[filesystem]`",
    ),
    (
        "tags",
        "labels policies can aim at with `tag:<label>`, e.g. `[finance]`",
    ),
];

/// Documented keys the connector service reads from `extra` (kept as
/// written), not the parser
#[cfg(test)]
pub const EXTRA_FRONTMATTER_KEYS: &[&str] = &["connectors", "tags"];

#[derive(Serialize)]
struct FrontmatterOut<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    base_image: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_mb: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shell_timeout_s: Option<u32>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    ports: &'a [u16],
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    env: &'a BTreeMap<String, String>,
    #[serde(rename = "allowed-tools", skip_serializing_if = "Option::is_none")]
    allowed_tools: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    requires_approval: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pilots: Vec<PilotItemOut<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    aws: Option<&'a AwsPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    network: Option<&'a NetworkPolicy>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    serves: Vec<&'a ServesCapability>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    provides: &'a [String],
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    accepts_delegation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_delegation_concurrent: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime_config: Option<&'a RuntimeConfig>,
    #[serde(flatten)]
    extra: &'a BTreeMap<String, serde_yaml::Value>,
}

/// `env:` values as text: YAML writes `DEVELOPMENT: true` and `PORT: 8080`
/// without quotes, so booleans and numbers are read as their text. Lists,
/// maps and nulls are refused.
fn env_strings(env: BTreeMap<String, serde_yaml::Value>) -> DomainResult<BTreeMap<String, String>> {
    use serde_yaml::Value;
    env.into_iter()
        .map(|(name, value)| {
            let text = match value {
                Value::String(s) => s,
                Value::Bool(b) => b.to_string(),
                Value::Number(n) => n.to_string(),
                _ => {
                    return Err(DomainError::invalid(
                        "container",
                        "env",
                        format!("{name} must be plain text, a number or true/false"),
                    ))
                }
            };
            Ok((name, text))
        })
        .collect()
}

/// Splits `---` delimited YAML frontmatter from the body. No opening
/// `---` means no frontmatter; an opening without a close is an error.
/// Handles a BOM and CRLF line endings.
pub fn split_frontmatter(content: &str) -> Result<(Option<&str>, &str), String> {
    let content = content.trim_start_matches('\u{feff}');
    let mut offset = 0;
    let mut yaml_start = 0;
    for (index, line) in content.split_inclusive('\n').enumerate() {
        let start = offset;
        offset += line.len();
        let is_delimiter = line.trim_end() == "---";
        if index == 0 {
            if !is_delimiter {
                return Ok((None, content));
            }
            yaml_start = offset;
        } else if is_delimiter {
            return Ok((Some(&content[yaml_start..start]), &content[offset..]));
        }
    }
    if offset > 0 && content.lines().next().map(str::trim_end) == Some("---") {
        return Err("missing closing '---'".to_string());
    }
    Ok((None, content))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> AgentId {
        AgentId::parse(s).unwrap()
    }

    const FULL: &str = r#"---
name: Research Agent
description: Finds papers
model: claude:claude-sonnet-5
image: nandi/research:latest
memory_mb: 2048
cpu: 1.5
shell_timeout_s: 600
allowed-tools: [shell, read_file]
requires_approval: [shell]
pilots: [browser]
command: run.sh
network:
  allow:
    - host: API.example.com
      methods: [get]
aws:
  mode: keys
  services:
    - service: s3
      actions: [GetObject]
---

# Researcher
Find papers.
"#;

    #[test]
    fn parses_every_field() {
        let agent = Agent::from_agent_md(id("research"), FULL).unwrap();
        assert_eq!(agent.name(), "Research Agent");
        assert_eq!(agent.description(), "Finds papers");
        assert_eq!(agent.model().unwrap().to_string(), "claude:claude-sonnet-5");
        assert_eq!(agent.model().unwrap().provider_kind(), Provider::Anthropic);
        assert_eq!(agent.container().image(), Some("nandi/research:latest"));
        assert_eq!(agent.container().memory_mb(), Some(2048));
        assert_eq!(agent.container().cpu(), Some(1.5));
        assert_eq!(agent.container().shell_timeout_s(), Some(600));
        assert!(agent.allows_tool("read_file") && !agent.allows_tool("write_file"));
        assert!(agent.requires_approval_for("shell"));
        assert!(!agent.requires_approval_for("read_file"));
        assert_eq!(agent.capabilities().pilots()[0].as_str(), "browser");
        assert_eq!(
            agent.capabilities().network().allow[0].host,
            "api.example.com"
        );
        assert_eq!(agent.agent_body(), "# Researcher\nFind papers.");
        assert!(agent.extra.contains_key("command"));
    }

    #[test]
    fn rejects_pilot_options_at_the_top_level() {
        for key in ["allow", "values", "secrets"] {
            let md = format!("---\npilots: [browser]\n{key}: [interact]\n---\nBody\n");
            let err = Agent::from_agent_md(id("a"), &md).unwrap_err().to_string();
            assert!(
                err.contains(&format!("`{key}` belongs under a pilot entry")),
                "{err}"
            );
        }
    }

    #[test]
    fn accepts_pilot_options_under_the_pilot_and_keeps_other_extra_keys() {
        let md =
            "---\npilots:\n  - id: browser\n    allow: [interact]\ncommand: run.sh\n---\nBody\n";
        let agent = Agent::from_agent_md(id("a"), md).unwrap();
        assert!(agent.extra.contains_key("command"));
        assert!(!agent.extra.contains_key("allow"));
    }

    #[test]
    fn round_trips_through_agent_md() {
        let agent = Agent::from_files(id("research"), FULL, Some("Cite sources.")).unwrap();
        let agent_md = agent.to_agent_md();
        let again = Agent::from_files(id("research"), &agent_md, Some(&agent.to_instructions_md()))
            .unwrap();
        assert_eq!(again, agent);
        // Rendering is stable
        assert_eq!(again.to_agent_md(), agent_md);
        assert!(agent_md.contains("command: run.sh"), "{agent_md}");

        let minimal = Agent::from_agent_md(id("plain"), "Just a prompt").unwrap();
        let again = Agent::from_agent_md(id("plain"), &minimal.to_agent_md()).unwrap();
        assert_eq!(again, minimal);
        assert_eq!(minimal.name(), "plain");
        assert!(minimal.model().is_none());
    }

    #[test]
    fn handles_crlf_bom_and_empty_frontmatter() {
        let agent =
            Agent::from_agent_md(id("w"), "\u{feff}---\r\nname: Win\r\n---\r\nBody\r\n").unwrap();
        assert_eq!(agent.name(), "Win");
        assert_eq!(agent.agent_body(), "Body");
        assert_eq!(
            Agent::from_agent_md(id("e"), "---\n---\nBody")
                .unwrap()
                .agent_body(),
            "Body"
        );
        assert!(Agent::from_agent_md(id("e"), "").is_ok());
    }

    #[test]
    fn parses_delegation_fields_and_defaults_them_off() {
        let content = "---
name: R
serves:
  - name: find-papers
    description: Finds papers
    input_schema: {type: object}
accepts_delegation: true
max_delegation_concurrent: 2
---
Body";
        let agent = Agent::from_agent_md(id("r"), content).unwrap();
        let caps = agent.capabilities();
        assert!(caps.accepts_delegation());
        assert_eq!(caps.delegation_limit(), 2);
        assert_eq!(caps.serves()[0].name, "find-papers");
        assert_eq!(
            caps.serves()[0].input_schema,
            Some(serde_json::json!({"type": "object"}))
        );
        let again = Agent::from_agent_md(id("r"), &agent.to_agent_md()).unwrap();
        assert_eq!(again, agent);

        let plain = Agent::from_agent_md(
            id("p"),
            "---
name: P
---
",
        )
        .unwrap();
        assert!(!plain.capabilities().accepts_delegation());
        assert!(plain.capabilities().serves().is_empty());
        let md = plain.to_agent_md();
        assert!(!md.contains("serves") && !md.contains("delegation"), "{md}");
        assert!(Agent::from_agent_md(
            id("z"),
            "---
max_delegation_concurrent: 0
---
"
        )
        .is_err());
    }

    #[test]
    fn a_half_merged_file_isnt_an_agent() {
        let merged =
            "---\nname: A\n---\n<<<<<<< HEAD\nBe brief.\n=======\nBe thorough.\n>>>>>>> 8a5fc95\n";
        let error = Agent::from_agent_md(id("a"), merged)
            .unwrap_err()
            .to_string();
        assert!(error.contains("merge conflict"), "{error}");
        assert!(Agent::from_files(id("a"), "---\nname: A\n---\nHi\n", Some(merged)).is_err());
        // A Markdown heading underline isn't a conflict
        let heading = "---\nname: A\n---\nRules\n=======\nBe brief.\n";
        assert!(Agent::from_agent_md(id("a"), heading).is_ok());
    }

    #[test]
    fn allowing_sites_adds_them_to_network_allow_once() {
        let id = AgentId::parse("browser").unwrap();
        let mut agent = Agent::from_agent_md(
            id.clone(),
            "---
name: Browser
network:
  allow:
    - host: example.com
---
Body
",
        )
        .unwrap();
        assert!(agent
            .allow_sites(&["Shop.Example.org".into(), "*.shop.example.org".into()])
            .unwrap());
        let hosts: Vec<&str> = agent
            .capabilities()
            .network()
            .allow
            .iter()
            .map(|r| r.host.as_str())
            .collect();
        assert_eq!(
            hosts,
            ["example.com", "shop.example.org", "*.shop.example.org"]
        );
        assert!(
            !agent.allow_sites(&["example.com".into()]).unwrap(),
            "already there"
        );
        // Written back, and read again the same
        let again = Agent::from_agent_md(id, &agent.to_agent_md()).unwrap();
        assert_eq!(
            again.capabilities().network(),
            agent.capabilities().network()
        );
        assert!(agent.allow_sites(&["a.*.com".into()]).is_err());
    }

    #[test]
    fn a_site_secret_added_by_the_user_round_trips_by_name() {
        let id = AgentId::parse("shopper").unwrap();
        let mut agent = Agent::from_agent_md(
            id.clone(),
            "---
name: Shopper
pilots:
  - id: browser
    allow: [interact]
---
Buy things.
",
        )
        .unwrap();
        let entry = agent.add_pilot_secret("browser", "ACME_PASSWORD").unwrap();
        assert_eq!(entry.as_str(), "nandi.pilot.shopper.acme-password");
        // The same again changes nothing; the file keeps the name and entry
        assert_eq!(
            agent.add_pilot_secret("browser", "ACME_PASSWORD").unwrap(),
            entry
        );
        let again = Agent::from_agent_md(id, &agent.to_agent_md()).unwrap();
        let options = again.capabilities().pilot_options("browser").unwrap();
        assert_eq!(options.secrets["ACME_PASSWORD"], entry);
        assert!(options.allows("interact"), "the rest is kept");

        // Names are typed in capitals; only a listed pilot takes one
        assert!(agent.add_pilot_secret("browser", "acme").is_err());
        assert!(agent.add_pilot_secret("browser-headless", "X").is_err());
    }

    #[test]
    fn pilots_are_added_and_removed_and_round_trip() {
        let id = AgentId::parse("shopper").unwrap();
        let mut agent = Agent::from_agent_md(
            id.clone(),
            "---
name: Shopper
pilots:
  - id: browser
    allow: [interact]
---
Buy things.
",
        )
        .unwrap();
        assert!(agent.add_pilot("browser-headless").unwrap());
        assert!(!agent.add_pilot("browser").unwrap(), "listed already");
        assert!(agent.add_pilot("../x").is_err());
        let again = Agent::from_agent_md(id.clone(), &agent.to_agent_md()).unwrap();
        let listed: Vec<&str> = again
            .capabilities()
            .pilots()
            .iter()
            .map(|p| p.as_str())
            .collect();
        assert_eq!(listed, ["browser", "browser-headless"]);
        assert!(again.capabilities().pilot_options("browser").is_some());

        // Removing drops its options too
        assert!(agent.remove_pilot("browser"));
        assert!(!agent.remove_pilot("browser"));
        let again = Agent::from_agent_md(id, &agent.to_agent_md()).unwrap();
        assert_eq!(again.capabilities().pilots().len(), 1);
        assert!(again.capabilities().pilot_options("browser").is_none());
    }

    #[test]
    fn provides_is_shorthand_for_bare_serves_entries() {
        let content = "---
name: R
serves:
  - name: find-papers
    description: Finds papers
provides: [test-cap, find-papers]
---
Body";
        let agent = Agent::from_agent_md(id("r"), content).unwrap();
        let names: Vec<&str> = agent
            .capabilities()
            .serves()
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, ["find-papers", "test-cap"]);
        assert_eq!(agent.capabilities().provides(), ["test-cap"]);
        // Written back as it was: test-cap under provides, not serves
        let md = agent.to_agent_md();
        assert!(md.contains("provides:\n- test-cap"), "{md}");
        assert_eq!(md.matches("name: test-cap").count(), 0, "{md}");
        let again = Agent::from_agent_md(id("r"), &md).unwrap();
        assert_eq!(again, agent);

        assert!(Agent::from_agent_md(id("z"), "---\nprovides: [a, a]\n---\n").is_err());
        assert!(Agent::from_agent_md(id("z"), "---\nprovides: ['a b']\n---\n").is_err());
    }

    #[test]
    fn every_frontmatter_key_is_documented() {
        let keys: Vec<&str> = AGENT_FRONTMATTER_KEYS.iter().map(|(k, _)| *k).collect();
        // Every documented key is one the parser reads (none land in `extra`)
        let yaml = "name: A\ndescription: d\nmodel: claude:claude-sonnet-5\nimage: img\nbase_image: base\n\
            memory_mb: 512\ncpu: 1\nshell_timeout_s: 120\nports: [3000]\nenv: {LANG: en_GB}\nallowed-tools: [shell]\nrequires_approval: [shell]\n\
            pilots: []\naws: {services: []}\nnetwork: {allow: []}\n\
            serves: [{name: x, description: y}]\nprovides: [z]\naccepts_delegation: true\n\
            max_delegation_concurrent: 2\nruntime: claude-code\nruntime_config: {model: sonnet}\n\
            connectors: [filesystem]\ntags: [finance]\n";
        let fm: Frontmatter = serde_yaml::from_str(yaml).unwrap();
        // `image` and `base_image` exclude each other: the agents keep one
        let yaml_image = yaml.replace("base_image: base\n", "");
        let yaml_base = yaml.replace("image: img\n", "");
        let tagged =
            Agent::from_agent_md(id("a"), &format!("---\n{yaml_image}---\nBody\n")).unwrap();
        assert_eq!(tagged.tags(), ["finance"]);
        let undocumented: Vec<&String> = fm
            .extra
            .keys()
            .filter(|k| !EXTRA_FRONTMATTER_KEYS.contains(&k.as_str()))
            .collect();
        assert!(undocumented.is_empty(), "undocumented: {undocumented:?}");
        let written: Vec<String> = serde_yaml::from_str::<serde_yaml::Mapping>(yaml)
            .unwrap()
            .keys()
            .filter_map(|k| k.as_str().map(str::to_string))
            .collect();
        assert_eq!(written, keys, "the fixture covers every documented key");

        // Every key the writer emits is documented
        for yaml in [&yaml_image, &yaml_base] {
            let agent = Agent::from_agent_md(id("a"), &format!("---\n{yaml}---\nBody\n")).unwrap();
            let agent_md = agent.to_agent_md();
            let (out, _) = split_frontmatter(&agent_md).unwrap();
            let out: serde_yaml::Mapping = serde_yaml::from_str(out.unwrap()).unwrap();
            for key in out.keys().filter_map(|k| k.as_str()) {
                assert!(
                    keys.contains(&key),
                    "'{key}' missing from AGENT_FRONTMATTER_KEYS"
                );
            }
        }
    }

    #[test]
    fn base_image_round_trips_and_excludes_image() {
        let md =
            "---\nname: A\nbase_image: registry.corp:5000/team/python-ml:3.11-Slim\n---\nBody\n";
        let agent = Agent::from_agent_md(id("a"), md).unwrap();
        assert_eq!(
            agent.container().base_image(),
            Some("registry.corp:5000/team/python-ml:3.11-Slim")
        );
        assert_eq!(agent.container().image(), None);
        let again = Agent::from_agent_md(id("a"), &agent.to_agent_md()).unwrap();
        assert_eq!(again.container(), agent.container());

        let both = "---\nimage: a:1\nbase_image: b:1\n---\n";
        let err = Agent::from_agent_md(id("a"), both).unwrap_err().to_string();
        assert!(err.contains("not both"), "{err}");
    }

    #[test]
    fn ports_are_checked_and_kept() {
        let agent = Agent::from_agent_md(id("a"), "---\nports: [3000, 8080]\n---\n").unwrap();
        assert_eq!(agent.container().ports(), [3000, 8080]);
        let again = Agent::from_agent_md(id("a"), &agent.to_agent_md()).unwrap();
        assert_eq!(again.container().ports(), [3000, 8080]);
        // None written when there are none
        let plain = Agent::from_agent_md(id("a"), "---\nname: A\n---\n").unwrap();
        assert!(!plain.to_agent_md().contains("ports"));

        assert_eq!(container_ports(vec![1, 65_535]).unwrap(), [1, 65_535]);
        for (ports, why) in [
            (vec![0], "not a port"),
            (vec![65_536], "not a port"),
            (vec![3000, 3000], "twice"),
            (vec![1, 2, 3, 4, 5, 6], "at most 5"),
        ] {
            let err = container_ports(ports.clone()).unwrap_err().to_string();
            assert!(err.contains(why), "{ports:?}: {err}");
        }
    }

    fn env_of(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn env_round_trips_through_agent_md() {
        // YAML's bare `true` and numbers are read as their text
        let yaml = "---\nenv:\n  DEVELOPMENT: true\n  PORT: 8080\n  LOG_LEVEL: debug\n---\n";
        let agent = Agent::from_agent_md(id("a"), yaml).unwrap();
        let want = env_of(&[
            ("DEVELOPMENT", "true"),
            ("LOG_LEVEL", "debug"),
            ("PORT", "8080"),
        ]);
        assert_eq!(agent.container().env(), &want);
        let md = agent.to_agent_md();
        let again = Agent::from_agent_md(id("a"), &md).unwrap();
        assert_eq!(again.container().env(), &want);
        // Not left in `extra`, and nothing written when there is none
        assert!(!agent.extra().contains_key("env"));
        let plain = Agent::from_agent_md(id("a"), "---\nname: A\n---\n").unwrap();
        assert!(plain.container().env().is_empty());
        assert!(!plain.to_agent_md().contains("env"));
    }

    #[test]
    fn env_refuses_secrets_and_what_nandi_sets() {
        assert!(container_env(env_of(&[("DEVELOPMENT", "true"), ("_X1", "")])).is_ok());
        let secret_like = [
            "API_KEY",
            "GITHUB_TOKEN",
            "DB_SECRET",
            "MYSQL_PASSWORD",
            "GCP_CREDENTIALS",
            "TOKEN",
            "APIKEY",
        ];
        for name in secret_like {
            let err = container_env(env_of(&[(name, "x")]))
                .unwrap_err()
                .to_string();
            assert!(err.contains("Lock box"), "{name}: {err}");
        }
        let owned = [
            "AWS_REGION",
            "AWS_PROFILE",
            "ANTHROPIC_BASE_URL",
            "OPENAI_BASE_URL",
            "GEMINI_MODEL",
            "GOOGLE_API_ENDPOINT",
            "NANDI_AGENT_ID",
            "NANDI_LLM_PROXY",
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "NO_PROXY",
            "http_proxy",
            "https_proxy",
            "no_proxy",
            "HOME",
            "USER",
        ];
        for name in owned {
            let err = container_env(env_of(&[(name, "x")]))
                .unwrap_err()
                .to_string();
            assert!(err.contains("Lock box"), "{name}: {err}");
        }
        // Lower case is refused at load time too, not just upper case
        for name in ["https_proxy", "http_proxy", "no_proxy"] {
            let md = format!("---\nenv:\n  {name}: http://proxy\n---\n");
            let err = Agent::from_agent_md(id("a"), &md).unwrap_err().to_string();
            assert!(err.contains("Lock box"), "{name}: {err}");
        }
        // Refused when read from agent.md too
        let err = Agent::from_agent_md(id("a"), "---\nenv:\n  API_KEY: abc\n---\n")
            .unwrap_err()
            .to_string();
        assert!(err.contains("Lock box"), "{err}");
    }

    #[test]
    fn env_catches_secrets_by_name_and_by_value() {
        for name in [
            "DB_PASS",
            "GITHUB_PAT",
            "BASIC_AUTH",
            "SENTRY_DSN",
            "BEARER",
            "SESSION_COOKIE",
            "GITHUBTOKEN",
            "MYAPIKEY",
            "STRIPE_SECRETKEY",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "AZURE_CLIENT_SECRET",
            "AZURE_TENANT_ID",
        ] {
            let err = container_env(env_of(&[(name, "x")]))
                .unwrap_err()
                .to_string();
            assert!(err.contains("Lock box"), "{name}: {err}");
        }
        // Names that only resemble a secret stay allowed
        let fine = env_of(&[
            ("DEVELOPMENT", "true"),
            ("LOG_LEVEL", "debug"),
            ("AUTHOR", "Ada"),
            ("PATH_PREFIX", "/app"),
            ("PATHS", "a"),
            ("PASSIVE_MODE", "1"),
            ("KEYBOARD_LAYOUT", "us"),
            ("TOKENIZERS_PARALLELISM", "false"),
        ]);
        assert!(container_env(fine).is_ok());

        for value in [
            "sk-ant-api03-abcdef",
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "github_pat_11ABCDEFG0abcdef",
            "AKIAIOSFODNN7EXAMPLE",
            "xoxb-123-456-abc",
            "https://user:hunter2@example.com/repo.git",
            "postgres://app:s3cret@db:5432/app",
            "-----BEGIN PRIVATE KEY-----",
        ] {
            let err = container_env(env_of(&[("TARGET", value)]))
                .unwrap_err()
                .to_string();
            assert!(err.contains("Lock box"), "{value}: {err}");
        }
        // Plain values and URLs without a password pass
        for value in [
            "true",
            "https://example.com/path?a=b",
            "https://user@example.com/repo.git",
            "postgres://db:5432/app",
            "task-1",
            "AKIA",
        ] {
            assert!(
                container_env(env_of(&[("TARGET", value)])).is_ok(),
                "{value}"
            );
        }
    }

    #[test]
    fn env_refuses_what_decides_which_programs_run() {
        for name in [
            "PATH",
            "path",
            "DOCKER_HOST",
            "DOCKER_CONFIG",
            "BASH_ENV",
            "ENV",
            "NODE_OPTIONS",
            "NODE_PATH",
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "DYLD_INSERT_LIBRARIES",
            "PYTHONPATH",
            "PYTHONSTARTUP",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
        ] {
            let err = container_env(env_of(&[(name, "x")]))
                .unwrap_err()
                .to_string();
            assert!(err.contains("Nandi manages"), "{name}: {err}");
        }
        assert!(container_env(env_of(&[("PATH_PREFIX", "/app"), ("ENVIRONMENT", "dev")])).is_ok());
    }

    #[test]
    fn env_refuses_tls_settings_with_the_reason() {
        for name in [
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
            "REQUESTS_CA_BUNDLE",
            "CURL_CA_BUNDLE",
            "NODE_EXTRA_CA_CERTS",
            "NODE_TLS_REJECT_UNAUTHORIZED",
            "PIP_CERT",
            "GIT_SSL_CAINFO",
            "ssl_cert_file",
        ] {
            let err = container_env(env_of(&[(name, "x")]))
                .unwrap_err()
                .to_string();
            assert!(err.contains("egress proxy"), "{name}: {err}");
        }
    }

    #[test]
    fn env_checks_names_values_and_count() {
        for (name, why) in [
            ("lower", "not a variable name"),
            ("1ABC", "not a variable name"),
            ("A-B", "not a variable name"),
            ("A B", "not a variable name"),
            ("", "not a variable name"),
        ] {
            let err = container_env(env_of(&[(name, "x")]))
                .unwrap_err()
                .to_string();
            assert!(err.contains(why), "{name}: {err}");
        }
        let long = "x".repeat(MAX_ENV_VALUE_CHARS + 1);
        let err = container_env(env_of(&[("LONG", long.as_str())]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("longer than"), "{err}");
        let ok = "x".repeat(MAX_ENV_VALUE_CHARS);
        assert!(container_env(env_of(&[("LONG", ok.as_str())])).is_ok());
        let err = container_env(env_of(&[("A", "1\n2")]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("single line"), "{err}");
        let many: BTreeMap<String, String> = (0..=MAX_ENV_VARS)
            .map(|i| (format!("VAR_{i}"), String::new()))
            .collect();
        let err = container_env(many).unwrap_err().to_string();
        assert!(err.contains("at most"), "{err}");
        // Lists and maps aren't values
        let err = Agent::from_agent_md(id("a"), "---\nenv:\n  A: [1, 2]\n---\n")
            .unwrap_err()
            .to_string();
        assert!(err.contains("plain text"), "{err}");
    }

    #[test]
    fn image_references_are_checked() {
        let digest = format!("python@sha256:{}", "a".repeat(64));
        for good in [
            "python:3.12-slim",
            "ubuntu",
            "ghcr.io/acme/tools:1.4",
            "localhost:5000/tools",
            "Registry.Corp:5000/team/ml:V2",
            digest.as_str(),
        ] {
            assert_eq!(
                image_ref("base_image", Some(format!("  {good} "))).unwrap(),
                Some(good.to_string()),
                "{good}"
            );
        }
        assert_eq!(image_ref("base_image", Some("  ".into())).unwrap(), None);
        for (bad, why) in [
            ("--privileged", "not an image reference"),
            ("a b", "spaces"),
            ("tools;rm", "only letters"),
            ("Acme/Tools:1", "lowercase"),
            ("python@sha256:abc", "digest"),
            ("python:", "not an image reference"),
        ] {
            let err = image_ref("base_image", Some(bad.into()))
                .unwrap_err()
                .to_string();
            assert!(err.contains(why), "{bad}: {err}");
        }
    }

    #[test]
    fn rejects_invalid_files() {
        for (content, expected) in [
            ("---\nname: [unclosed\n---\n", "Invalid agent.md"),
            ("---\nname: No end\n", "missing closing"),
            ("---\nmodel: gemini:pro\n---\n", "unknown"),
            ("---\nmodel: claude\n---\n", "provider"),
            ("---\ncpu: -1\n---\n", "cpu"),
            ("---\nshell_timeout_s: 0\n---\n", "shell_timeout_s"),
            ("---\nshell_timeout_s: 7200\n---\n", "shell_timeout_s"),
            (
                "---\nnetwork:\n  allow:\n    - host: \"a.*.com\"\n---\n",
                "invalid host",
            ),
            ("---\naws:\n  mode: root\n---\n", "Invalid agent.md"),
            ("---\npilots: [\"../x\"]\n---\n", "pilot"),
        ] {
            let error = Agent::from_agent_md(id("a"), content)
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "{content:?}: {error}");
        }
    }

    #[test]
    fn new_enforces_invariants() {
        assert!(Agent::new(AgentDraft::named(id("a"), "  ")).is_err());
        let mut draft = AgentDraft::named(id("a"), "A");
        draft.agent_body = "x".repeat(MAX_INSTRUCTIONS_CHARS + 1);
        assert!(Agent::new(draft).is_err());
        assert!(
            AgentId::parse("Not_Valid").is_err(),
            "IDs are checked by their type"
        );

        let mut agent = Agent::new(AgentDraft::named(id("a"), "A")).unwrap();
        assert!(agent.update_profile("", "x").is_err());
        assert_eq!(agent.name(), "A", "a failed update changes nothing");
    }

    #[test]
    fn forks_drop_source_metadata_and_keep_the_rest() {
        let original = Agent::from_agent_md(
            id("arxiv"),
            "---\nname: ArXiv\nmodel: claude:claude-sonnet-5\nsource: github.com/a/b\npublisher: alice\nversion: 1.2.0\ncustom: kept\nallowed-tools: [shell]\n---\nSearch arXiv.",
        )
        .unwrap();
        let fork = original.forked(id("my-arxiv"), " My ArXiv ").unwrap();
        assert_eq!(fork.id().as_str(), "my-arxiv");
        assert_eq!(fork.name(), "My ArXiv");
        assert_eq!(fork.agent_body(), "Search arXiv.");
        assert_eq!(fork.model(), original.model());
        let md = fork.to_agent_md();
        for dropped in ["source:", "publisher:", "version:"] {
            assert!(!md.contains(dropped), "{dropped} in {md}");
        }
        assert!(md.contains("custom: kept"));
        assert!(md.contains("allowed-tools"));
        assert!(original.forked(id("x"), "  ").is_err());
    }

    #[test]
    fn instructions_extend_the_system_prompt() {
        let mut agent = Agent::from_agent_md(id("a"), "---\nname: A\n---\nBe kind.").unwrap();
        assert_eq!(agent.system_prompt(), "Be kind.");
        agent.update_instructions("  Cite sources.\n").unwrap();
        assert_eq!(agent.system_prompt(), "Be kind.\n\nCite sources.");
        assert_eq!(agent.to_instructions_md(), "Cite sources.\n");
        assert!(agent
            .update_instructions(&"x".repeat(MAX_INSTRUCTIONS_CHARS + 1))
            .is_err());
    }

    #[test]
    fn defaults_to_sandboxed_tools_without_asking_and_the_settings_model() {
        let agent = Agent::from_agent_md(id("a"), "---\nname: A\n---\n").unwrap();
        assert!(agent.allows_tool("anything"));
        assert!(
            !agent.requires_approval_for("shell") && !agent.requires_approval_for("write_file")
        );
        let default = ModelRef::parse("deepseek:deepseek-flash").unwrap();
        assert_eq!(agent.effective_model(&default), default);
    }

    #[test]
    fn model_refs_parse_both_forms() {
        let text: ModelRef = serde_yaml::from_str("ollama:llama3.2").unwrap();
        let mapping: ModelRef = serde_yaml::from_str("{provider: ollama, name: llama3.2}").unwrap();
        assert_eq!(text, mapping);
        assert_eq!(
            serde_yaml::to_string(&text).unwrap().trim(),
            "ollama:llama3.2"
        );
        assert!(ModelRef::parse("ollama:").is_err());
    }

    #[test]
    fn pilot_options_round_trip_and_typos_are_errors() {
        let id = AgentId::parse("shopper").unwrap();
        let skill = "---
name: Shopper
pilots:
  - opendesk
  - id: browser-headless
    allow: [interact, submit]
    values: {email: dev@acme.test}
    secrets: {SITE_PASSWORD: nandi.pilot.shopper.site}
---
Buy things.
";
        let agent = Agent::from_agent_md(id.clone(), skill).unwrap();
        let options = agent
            .capabilities()
            .pilot_options("browser-headless")
            .unwrap();
        assert!(options.allows("submit") && !options.allows("pay"));
        assert_eq!(options.values["email"], "dev@acme.test");
        assert_eq!(
            options.secrets["SITE_PASSWORD"].as_str(),
            "nandi.pilot.shopper.site"
        );
        assert!(agent.capabilities().pilot_options("opendesk").is_none());
        // Written back the same way: a bare ID, and a mapping
        let again = Agent::from_agent_md(id.clone(), &agent.to_agent_md()).unwrap();
        assert_eq!(again.capabilities(), agent.capabilities());
        assert!(agent.to_agent_md().contains("- opendesk"));

        for bad in [
            "pilots:
  - id: browser
    alow: [submit]",
            "pilots:
  - id: browser
    allow: [everything]",
            "pilots:
  - id: browser
    secrets: {password: nandi.pilot.x}",
            "pilots:
  - id: browser
    secrets: {PASSWORD: hunter2}",
        ] {
            let skill = format!(
                "---
{bad}
---
"
            );
            assert!(Agent::from_agent_md(id.clone(), &skill).is_err(), "{bad}");
        }
    }
}
