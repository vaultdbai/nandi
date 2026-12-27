//! External MCP servers (`kind: mcp`): a process over stdio (`config.command`,
//! `args` and `env`) or a Streamable HTTP endpoint (`config.url`). Secrets
//! come from the keyring: for stdio every `secret_refs` key is an environment
//! variable; for HTTP, `secret_refs.bearer_token` is sent as the bearer token.
//!
//! A stdio server runs in its own container ([`Placement::Container`]): the
//! connectors image (`nandi-connectors`: Node, Python and uv, so `npx` and
//! `uvx` work), or the image its `config.image` names when it needs
//! something unusual, read-only, no capabilities, on the internal `nandi-agents` network
//! whose only way out is the egress proxy, as `connector:<id>`. It runs on
//! the host only for agents whose policy lists it in
//! `connectors.run_on_host` (desktop tools).
//!
//! An external server's tools all need approval unless `config.safe_tools`
//! lists them: the server's own hints aren't trusted for that.

use std::collections::HashSet;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use rmcp::model::CallToolRequestParams;
use rmcp::service::{RunningService, RxJsonRpcMessage, TxJsonRpcMessage};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{StreamableHttpClientTransport, Transport};
use rmcp::{Peer, RoleClient, ServiceExt};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::Child;

use super::catalog::{config_list, config_str, ConnectorDefinition};
use super::remote::RemoteGuard;
use super::{Connector, ConnectorDecl, ToolDef};
use crate::sandbox::{SandboxSpec, Tmpfs};
use crate::services::domain::agent::image_ref;
use crate::services::domain::connector_package::OAUTH_REF;
use crate::services::domain::mcp_server::HEADER_REF_PREFIX;
use crate::services::domain::net_guard::Reach;
use crate::services::secrets::Secrets;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Newline-delimited JSON-RPC over any reader/writer pair: a child's
/// stdout/stdin, or an in-memory pipe in tests.
pub struct LineTransport<R, W> {
    reader: BufReader<R>,
    writer: Arc<tokio::sync::Mutex<W>>,
}

impl<R, W> LineTransport<R, W>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    pub fn new(reader: R, writer: W) -> Self {
        Self {
            reader: BufReader::new(reader),
            writer: Arc::new(tokio::sync::Mutex::new(writer)),
        }
    }
}

impl<R, W> Transport<RoleClient> for LineTransport<R, W>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    type Error = std::io::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleClient>,
    ) -> impl std::future::Future<Output = Result<(), Self::Error>> + Send + 'static {
        let writer = self.writer.clone();
        let line = serde_json::to_string(&item).map(|mut line| {
            line.push('\n');
            line
        });
        async move {
            let line = line.map_err(std::io::Error::other)?;
            let mut writer = writer.lock().await;
            writer.write_all(line.as_bytes()).await?;
            writer.flush().await
        }
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleClient>> {
        loop {
            let mut line = String::new();
            match self.reader.read_line(&mut line).await {
                Ok(0) | Err(_) => return None,
                Ok(_) => {}
            }
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match serde_json::from_str(line) {
                Ok(message) => return Some(message),
                // Servers sometimes print banners on stdout; skip them
                Err(e) => log::debug!("Skipping a non-JSON-RPC line from an MCP server: {e}"),
            }
        }
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.writer.lock().await.shutdown().await
    }
}

/// Where a stdio MCP server runs
#[derive(Clone, PartialEq, Eq)]
pub enum Placement {
    /// Its own container; `proxy_token` is its egress identity
    /// (`connector:<id>`)
    Container { proxy_token: String },
    /// On the host, as the user (`connectors.run_on_host`)
    Host,
}

impl Placement {
    /// `container` or `host`, safe to log
    pub fn label(&self) -> &'static str {
        match self {
            Self::Container { .. } => "container",
            Self::Host => "host",
        }
    }
}

/// The proxy token is a live credential: it never reaches a log
impl std::fmt::Debug for Placement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Container { .. } => f
                .debug_struct("Container")
                .field("proxy_token", &"[redacted]")
                .finish(),
            Self::Host => f.write_str("Host"),
        }
    }
}

/// The egress proxy's name for a connector's container
pub fn proxy_identity(connector_id: &str) -> String {
    format!("{IDENTITY_PREFIX}{connector_id}")
}

/// The connector behind a [`proxy_identity`], if it is one
pub fn connector_of_identity(identity: &str) -> Option<&str> {
    identity.strip_prefix(IDENTITY_PREFIX)
}

const IDENTITY_PREFIX: &str = "connector:";

/// The container a stdio connector runs in
pub fn container_name(connector_id: &str) -> String {
    let safe: String = connector_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!(
        "nandi-connector-{}-{safe}",
        crate::utils::nandi_config::instance_tag()
    )
}

pub struct McpConnector {
    peer: Peer<RoleClient>,
    service: Mutex<Option<RunningService<RoleClient, ()>>>,
    child: Mutex<Option<Child>>,
    tools: Vec<ToolDef>,
    /// Tools whose annotations say `readOnlyHint: true`
    read_only: Vec<String>,
}

impl McpConnector {
    pub async fn connect(
        decl: &ConnectorDecl,
        definition: &ConnectorDefinition,
        secrets: &Secrets,
        placement: &Placement,
    ) -> Result<Self, String> {
        let mut safe: HashSet<String> = config_list(decl, "safe_tools").into_iter().collect();
        for sensitive in &definition.sensitive_tools {
            safe.remove(sensitive);
        }
        // A stdio server: its command, or (`docker run <image>`, a server
        // added here) the image's own entrypoint
        let command = config_str(decl, "command");
        let own_image = command.is_none() && config_str(decl, "url").is_none();
        if command.is_some() || (own_image && config_str(decl, "image").is_some()) {
            let mut env = Vec::new();
            for (name, entry) in &decl.secret_refs {
                let value = secrets.get(entry.as_str())?.ok_or_else(|| {
                    format!(
                        "Connector '{}' needs the keychain entry '{}'",
                        decl.id,
                        entry.as_str()
                    )
                })?;
                env.push((name.clone(), value));
            }
            if let Some(serde_yaml::Value::Mapping(map)) = decl.config.get("env") {
                for (key, value) in map {
                    if let (Some(key), Some(value)) = (key.as_str(), value.as_str()) {
                        env.push((key.to_string(), value.to_string()));
                    }
                }
            }
            let args = config_list(decl, "args");
            return match placement {
                Placement::Host => match &command {
                    Some(command) => Self::spawn(command, &args, env, safe).await,
                    None => Err(format!(
                        "Connector '{}' runs a container image: it can't run on the host",
                        decl.id
                    )),
                },
                Placement::Container { proxy_token } => {
                    let image = config_str(decl, "image")
                        .unwrap_or_else(|| crate::runtime::CONNECTORS_IMAGE.to_string());
                    Self::spawn_in_container(
                        decl.id.as_str(),
                        &image,
                        command.as_deref(),
                        &args,
                        env,
                        proxy_token,
                        safe,
                    )
                    .await
                }
            };
        }
        if let Some(url) = config_str(decl, "url") {
            let token = match decl.secret_refs.get("bearer_token") {
                Some(entry) => Some(secrets.get(entry.as_str())?.ok_or_else(|| {
                    format!(
                        "Connector '{}' needs the keychain entry '{}'",
                        decl.id,
                        entry.as_str()
                    )
                })?),
                None => None,
            };
            // Signed in with OAuth: a fresh token, renewed here on the host
            let token = match decl.secret_refs.get(OAUTH_REF) {
                Some(_) => Some(
                    super::mcp_oauth::access_token(decl.id.as_str(), secrets)
                        .await
                        .map_err(|e| format!("Not signed in to '{}': {e}", decl.id))?,
                ),
                None => token,
            };
            // Checked and pinned to its addresses before any token is sent.
            // The person chose this server: it may be on their private
            // network, never on this computer or cloud metadata
            let client = RemoteGuard::CHECKED
                .builder(&url, Reach::PrivateNetwork)
                .await
                .and_then(|b| {
                    b.pool_max_idle_per_host(0)
                        .build()
                        .map_err(|e| e.to_string())
                })
                .map_err(|e| format!("Connector '{}' can't reach its server: {e}", decl.id))?;
            let mut config = StreamableHttpClientTransportConfig::with_uri(url);
            config.auth_header = token;
            config.custom_headers = headers(decl, secrets)?;
            let transport = StreamableHttpClientTransport::with_client(client, config);
            return Self::serve(transport, None, safe).await;
        }
        Err(format!(
            "Connector '{}' needs config.command (stdio) or config.url (HTTP)",
            decl.id
        ))
    }

    async fn spawn(
        command: &str,
        args: &[String],
        env: Vec<(String, String)>,
        safe: HashSet<String>,
    ) -> Result<Self, String> {
        let mut cmd = host_command(command, args)?;
        cmd.envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Couldn't start '{command}': {e}"))?;
        let stdin = child.stdin.take().ok_or("No stdin for the MCP server")?;
        let stdout = child.stdout.take().ok_or("No stdout for the MCP server")?;
        if let Some(stderr) = child.stderr.take() {
            let command = command.to_string();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    log::debug!("[{command}] {line}");
                }
            });
        }
        Self::serve(LineTransport::new(stdout, stdin), Some(child), safe).await
    }

    /// Runs the server in its own container (see the module docs). Every
    /// variable is passed as `-e NAME`, so secrets never appear in a
    /// command line.
    async fn spawn_in_container(
        id: &str,
        image: &str,
        command: Option<&str>,
        args: &[String],
        mut env: Vec<(String, String)>,
        proxy_token: &str,
        safe: HashSet<String>,
    ) -> Result<Self, String> {
        use crate::services::egress::relay::{self, RelayImage};
        let ours = image == crate::runtime::CONNECTORS_IMAGE;
        // Pulled when missing (progress on `images://pull`)
        crate::services::images::ensure(crate::services::images::SandboxImage::Connectors).await?;
        if !ours && !crate::runtime::image_present(image).await.unwrap_or(false) {
            pull_image(image).await?;
        }
        relay::ensure_ready(RelayImage::Connectors).await?;
        env.extend(
            crate::services::egress::proxy_env(proxy_token)
                .into_iter()
                .filter_map(|pair| {
                    let (name, value) = pair.split_once('=')?;
                    Some((name.to_string(), value.to_string()))
                }),
        );
        // The company CA for the registries; our image joins it with the
        // system roots when Nandi puts the join script first (a command is
        // given: see `container_args`), so only then the bundle variables
        let company_ca = crate::services::egress::container_ca("/home/node");
        if let Some(ca) = company_ca.as_ref().filter(|_| ours && command.is_some()) {
            env.extend(ca.bundle_env.iter().filter_map(|pair| {
                let (name, value) = pair.split_once('=')?;
                Some((name.to_string(), value.to_string()))
            }));
        }
        let name = container_name(id);
        // A container left from an earlier run holds the name
        let _ = tokio::process::Command::new("docker")
            .args(["rm", "-f", &name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        let mut cmd = tokio::process::Command::new("docker");
        cmd.args(container_args(
            id,
            &name,
            image,
            &env,
            command,
            args,
            company_ca.as_ref(),
        ));
        #[cfg(windows)]
        {
            cmd.creation_flags(0x0800_0000);
        }
        cmd.envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let label = command.unwrap_or(image).to_string();
        let mut child = cmd.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "Docker is not installed".to_string(),
            _ => format!("Couldn't start the container for '{label}': {e}"),
        })?;
        let stdin = child.stdin.take().ok_or("No stdin for the MCP server")?;
        let stdout = child.stdout.take().ok_or("No stdout for the MCP server")?;
        if let Some(stderr) = child.stderr.take() {
            let label = format!("{name} {label}");
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    log::debug!("[{label}] {line}");
                }
            });
        }
        Self::serve(LineTransport::new(stdout, stdin), Some(child), safe).await
    }

    /// Initializes the MCP session over `transport` and lists its tools.
    pub async fn serve<T, E, A>(
        transport: T,
        child: Option<Child>,
        safe: HashSet<String>,
    ) -> Result<Self, String>
    where
        T: rmcp::transport::IntoTransport<RoleClient, E, A>,
        E: std::error::Error + Send + Sync + 'static,
    {
        let service = tokio::time::timeout(CONNECT_TIMEOUT, ().serve(transport))
            .await
            .map_err(|_| "The MCP server didn't answer in time".to_string())?
            .map_err(|e| format!("Couldn't connect to the MCP server: {e}"))?;
        let peer = service.peer().clone();
        let listed = peer
            .list_all_tools()
            .await
            .map_err(|e| format!("Couldn't list the MCP server's tools: {e}"))?;
        let read_only = listed
            .iter()
            .filter(|tool| {
                tool.annotations
                    .as_ref()
                    .and_then(|a| a.read_only_hint)
                    .unwrap_or(false)
            })
            .map(|tool| tool.name.to_string())
            .collect();
        let tools = listed
            .into_iter()
            .map(|tool| ToolDef {
                sensitive: !safe.contains(tool.name.as_ref()),
                name: tool.name.to_string(),
                description: tool.description.map(|d| d.to_string()).unwrap_or_default(),
                input_schema: Value::Object((*tool.input_schema).clone()),
            })
            .collect();
        Ok(Self {
            peer,
            service: Mutex::new(Some(service)),
            child: Mutex::new(child),
            tools,
            read_only,
        })
    }
}

/// `docker run` for a stdio connector: the agents' hardening, its network,
/// and `env` by name only
fn container_args(
    id: &str,
    name: &str,
    image: &str,
    env: &[(String, String)],
    command: Option<&str>,
    args: &[String],
    company_ca: Option<&crate::services::egress::company_ca::ContainerCa>,
) -> Vec<String> {
    let mut spec = SandboxSpec::new(image)
        .interactive()
        .remove_on_exit()
        .init()
        .name(name)
        .label("nandi.connector", id)
        .label(
            crate::services::agents::INSTANCE_LABEL,
            crate::utils::nandi_config::instance_tag(),
        )
        .tmpfs(Tmpfs::scratch("/tmp", 512))
        // `exec`: Docker mounts a tmpfs noexec by default, and uvx runs the
        // server it installs into ~/.cache
        .tmpfs(Tmpfs::home("/home/node", 512).exec())
        .network(&crate::services::egress::relay::agent_network())
        .env_names(env.iter().map(|(name, _)| name));
    // The company CA (slice 2.9i), read-only, for any image
    if let Some(ca) = company_ca {
        spec = spec.bind(
            &ca.source,
            crate::services::egress::company_ca::TARGET,
            crate::sandbox::Access::ReadOnly,
        );
    }
    match command {
        // Our image joins the CA with the system roots first, then runs the
        // command ([`crate::services::egress::company_ca::JOIN_SCRIPT`])
        Some(command) if company_ca.is_some() && image == crate::runtime::CONNECTORS_IMAGE => spec
            .entrypoint(crate::services::egress::company_ca::JOIN_SCRIPT)
            .command(std::iter::once(command))
            .command(args),
        // Past any entrypoint the image has
        Some(command) => spec.entrypoint(command).command(args),
        // `docker run <image>`: the image's own server
        None => spec.command(args),
    }
    .to_cli_args()
}

/// An HTTP server's headers (`secret_refs` `header:<Name>`), from the
/// keyring. They go only to the server's address, from the host
fn headers(
    decl: &ConnectorDecl,
    secrets: &Secrets,
) -> Result<
    std::collections::HashMap<reqwest::header::HeaderName, reqwest::header::HeaderValue>,
    String,
> {
    let mut out = std::collections::HashMap::new();
    for (key, entry) in &decl.secret_refs {
        let Some(name) = key.strip_prefix(HEADER_REF_PREFIX) else {
            continue;
        };
        let value = secrets.get(entry.as_str())?.ok_or_else(|| {
            format!(
                "Connector '{}' needs the keychain entry '{}'",
                decl.id,
                entry.as_str()
            )
        })?;
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("'{name}' isn't a header name"))?;
        let mut value = reqwest::header::HeaderValue::from_str(value.trim())
            .map_err(|_| format!("The {name} header's value isn't valid"))?;
        value.set_sensitive(true);
        out.insert(name, value);
    }
    Ok(out)
}

/// The arguments of `docker pull` for `image`. The name is checked
/// (`domain::agent::image_ref`) and follows `--`, so it can't be read as an
/// option.
fn pull_args(image: &str) -> Result<[String; 4], String> {
    let image = image_ref("image", Some(image.to_string()))?
        .ok_or_else(|| "The connector names no image to download".to_string())?;
    Ok(["pull".into(), "--quiet".into(), "--".into(), image])
}

/// `docker pull` for a connector that names its own image
async fn pull_image(image: &str) -> Result<(), String> {
    let args = pull_args(image)?;
    log::info!("Pulling the connector image {image}");
    let mut cmd = tokio::process::Command::new("docker");
    cmd.args(args).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }
    let output = tokio::time::timeout(Duration::from_secs(600), cmd.output())
        .await
        .map_err(|_| format!("Downloading {image} took too long"))?
        .map_err(|e| format!("Couldn't run docker to download {image}: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "Couldn't download the connector's image {image}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// `command args` on the host, never through a shell. On Windows `npx` and
/// other Node tools are `.cmd` shims: they start as `node <script>` instead
/// of through `cmd /C`, which would act on `&`, `|`, `%VAR%` in a
/// connector's arguments (see `host_launch`). `Err` when only a
/// shell could start it and an argument isn't safe for one. No console
/// window flashes up.
pub(crate) fn host_command(
    command: &str,
    args: &[String],
) -> Result<tokio::process::Command, String> {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let path = std::env::var_os("PATH");
        let launch = super::host_launch::plan(command, args, path.as_deref())?;
        let mut cmd = tokio::process::Command::new(&launch.program);
        cmd.args(&launch.args);
        cmd.creation_flags(CREATE_NO_WINDOW);
        Ok(cmd)
    }
    #[cfg(not(windows))]
    {
        let mut cmd = tokio::process::Command::new(command);
        cmd.args(args);
        Ok(cmd)
    }
}

/// Structured output if there is any, else the text blocks joined.
fn result_value(result: &Value) -> Result<Value, String> {
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = || {
        result["content"]
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|block| block["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    };
    if is_error {
        return Err(text());
    }
    match result.get("structuredContent") {
        Some(structured) if !structured.is_null() => Ok(structured.clone()),
        _ => Ok(Value::String(text())),
    }
}

impl Connector for McpConnector {
    fn list_tools(&self) -> Vec<ToolDef> {
        self.tools.clone()
    }

    fn read_only_hints(&self) -> Vec<String> {
        self.read_only.clone()
    }

    fn call_tool<'a>(
        &'a self,
        name: &'a str,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let mut params = CallToolRequestParams::new(name.to_string());
            params.arguments = match args {
                Value::Object(map) => Some(map.clone()),
                Value::Null => None,
                other => {
                    return Err(format!(
                        "Tool arguments must be a JSON object, got: {other}"
                    ))
                }
            };
            let result = self
                .peer
                .call_tool(params)
                .await
                .map_err(|e| format!("Tool '{name}' failed: {e}"))?;
            result_value(&serde_json::to_value(&result).unwrap_or_default())
        })
    }

    fn health_check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            if self.peer.is_transport_closed() {
                return Err("The MCP server's connection is closed".to_string());
            }
            self.peer
                .list_tools(None)
                .await
                .map(|_| ())
                .map_err(|e| format!("The MCP server didn't answer: {e}"))
        })
    }

    fn shutdown(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let service = self
                .service
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(service) = service {
                let _ = service.cancel().await;
            }
            let child = self.child.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(mut child) = child {
                let _ = child.kill().await;
            }
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pull_refuses_an_image_name_that_looks_like_an_option() {
        for bad in ["--help", "-oops", "", "  "] {
            assert!(pull_args(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            pull_args(" ghcr.io/acme/tools:1.4 ").unwrap(),
            ["pull", "--quiet", "--", "ghcr.io/acme/tools:1.4"]
        );
    }

    #[test]
    fn placement_debug_never_shows_the_proxy_token() {
        let placement = Placement::Container {
            proxy_token: "tok-live-1234".into(),
        };
        let shown = format!("{placement:?}");
        assert!(!shown.contains("tok-live-1234"), "{shown}");
        assert!(shown.contains("[redacted]"));
        assert_eq!(format!("{:?}", Placement::Host), "Host");
        assert_eq!(placement.label(), "container");
        assert_eq!(Placement::Host.label(), "host");
    }

    /// A minimal MCP server on the other end of an in-memory pipe: an
    /// `echo` tool (safe) and a `delete` tool (fails).
    pub(crate) async fn fake_server() -> McpConnector {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (server_read, mut server_write) = tokio::io::split(server);
        tokio::spawn(async move {
            let mut lines = BufReader::new(server_read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let request: Value = serde_json::from_str(&line).unwrap();
                let Some(id) = request.get("id").cloned() else {
                    continue; // notification
                };
                let result = match request["method"].as_str().unwrap() {
                    "initialize" => json!({
                        "protocolVersion": request["params"]["protocolVersion"],
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "fake", "version": "1.0.0"},
                    }),
                    "tools/list" => json!({"tools": [
                        {"name": "echo", "description": "Echoes", "inputSchema": {"type": "object"},
                         "annotations": {"readOnlyHint": true}},
                        {"name": "delete", "inputSchema": {"type": "object"}},
                    ]}),
                    "tools/call" if request["params"]["name"] == "echo" => json!({
                        "content": [{"type": "text", "text": request["params"]["arguments"]["text"]}],
                        "isError": false,
                    }),
                    "tools/call" => json!({
                        "content": [{"type": "text", "text": "nope"}],
                        "isError": true,
                    }),
                    _ => json!({}),
                };
                let response = json!({"jsonrpc": "2.0", "id": id, "result": result});
                let mut out = response.to_string();
                out.push('\n');
                if server_write.write_all(out.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let (read, write) = tokio::io::split(client);
        McpConnector::serve(
            LineTransport::new(read, write),
            None,
            HashSet::from(["echo".to_string()]),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn talks_mcp_over_a_line_transport() {
        let mcp = fake_server().await;
        let tools = mcp.list_tools();
        assert_eq!(tools.len(), 2);
        assert!(!tools[0].sensitive, "echo is in safe_tools");
        assert!(tools[1].sensitive, "everything else needs approval");
        assert_eq!(mcp.read_only_hints(), ["echo"], "the server's own hint");

        let echoed = mcp.call_tool("echo", &json!({"text": "hi"})).await;
        assert_eq!(echoed.unwrap(), json!("hi"));
        assert_eq!(
            mcp.call_tool("delete", &json!({})).await.unwrap_err(),
            "nope"
        );
        mcp.health_check().await.unwrap();
        mcp.shutdown().await;
    }

    #[test]
    fn connector_containers_are_hardened_and_get_no_secret_values() {
        let env = vec![
            ("GITHUB_TOKEN".to_string(), "ghp_secret".to_string()),
            (
                "HTTPS_PROXY".to_string(),
                "http://nandi:t@nandi-egress:11435".to_string(),
            ),
        ];
        let args = container_args(
            "github",
            "nandi-connector-github",
            crate::runtime::CONNECTORS_IMAGE,
            &env,
            Some("npx"),
            &["-y".to_string(), "@acme/github-mcp".to_string()],
            None,
        );
        let joined = args.join(" ");
        assert!(joined.starts_with("run -i --rm --init --name nandi-connector-github"));
        for flag in [
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--user=1000:1000",
            "--read-only",
            "--pids-limit=256",
            "--memory=1024m",
            format!(
                "--network={}",
                crate::services::egress::relay::agent_network()
            )
            .as_str(),
            "--entrypoint=npx",
        ] {
            assert!(joined.contains(flag), "{flag}: {joined}");
        }
        assert!(joined.contains("-e GITHUB_TOKEN -e HTTPS_PROXY"));
        assert!(
            !joined.contains("ghp_secret"),
            "values never in the command line"
        );
        assert!(
            joined.contains("--tmpfs=/home/node:rw,exec,"),
            "uvx runs what it installs in the home folder"
        );
        assert!(joined.ends_with("nandi-connectors:sandbox-7 -y @acme/github-mcp"));
        let tag = crate::utils::nandi_config::instance_tag();
        assert_eq!(
            container_name("a.b c"),
            format!("nandi-connector-{tag}-a-b-c")
        );
    }

    #[test]
    fn an_image_server_keeps_its_own_entrypoint() {
        let args = container_args(
            "gh",
            "nandi-connector-gh",
            "ghcr.io/github/github-mcp-server:v0.5.0",
            &[("GITHUB_PERSONAL_ACCESS_TOKEN".into(), "ghp_x".into())],
            None,
            &["stdio".to_string()],
            None,
        );
        let joined = args.join(" ");
        assert!(!joined.contains("--entrypoint"), "{joined}");
        assert!(joined.ends_with("github-mcp-server:v0.5.0 stdio"));
        assert!(joined.contains("--read-only") && joined.contains("--cap-drop=ALL"));
        assert!(!joined.contains("ghp_x"));
    }

    fn company_ca() -> crate::services::egress::company_ca::ContainerCa {
        crate::services::egress::company_ca::ContainerCa {
            source: "/data/company-ca.pem".to_string(),
            bundle_env: Vec::new(),
        }
    }

    #[test]
    fn our_image_joins_the_company_ca_before_the_connector_runs() {
        let args = container_args(
            "github",
            "nandi-connector-github",
            crate::runtime::CONNECTORS_IMAGE,
            &[],
            Some("npx"),
            &["-y".to_string(), "@acme/github-mcp".to_string()],
            Some(&company_ca()),
        );
        let joined = args.join(" ");
        assert!(
            joined.contains(
                "type=bind,source=/data/company-ca.pem,target=/etc/nandi/company-ca.pem,readonly"
            ),
            "read-only mount: {joined}"
        );
        assert!(
            joined.contains("--entrypoint=/opt/nandi/company-ca.sh"),
            "{joined}"
        );
        assert!(
            joined.ends_with("sandbox-7 npx -y @acme/github-mcp"),
            "{joined}"
        );
    }

    #[test]
    fn another_image_gets_the_ca_file_and_keeps_its_entrypoint() {
        let args = container_args(
            "gh",
            "nandi-connector-gh",
            "ghcr.io/github/github-mcp-server:v0.5.0",
            &[],
            None,
            &["stdio".to_string()],
            Some(&company_ca()),
        );
        let joined = args.join(" ");
        assert!(joined.contains("/etc/nandi/company-ca.pem"), "{joined}");
        assert!(!joined.contains("--entrypoint"), "{joined}");
        assert!(joined.ends_with("github-mcp-server:v0.5.0 stdio"));
    }

    #[tokio::test]
    async fn an_image_server_never_runs_on_the_host() {
        let manifest = crate::services::domain::ConnectorManifest::from_yaml(
            "connectors:\n  - id: gh\n    kind: mcp\n    config:\n      image: mcp/x:1.0\n",
        )
        .unwrap();
        let decl = manifest.get("gh").unwrap();
        let definition = super::super::catalog::definition_for(decl);
        let err = McpConnector::connect(decl, &definition, &Secrets::in_memory(), &Placement::Host)
            .await
            .err()
            .unwrap();
        assert!(err.contains("can't run on the host"), "{err}");
    }

    #[test]
    fn http_headers_come_from_the_keyring() {
        let manifest = crate::services::domain::ConnectorManifest::from_yaml(
            "connectors:\n  - id: lin\n    kind: mcp\n    config:\n      url: https://mcp.example.com/mcp\n    secret_refs:\n      header:X-Team: nandi.connector.lin.header.x-team\n",
        )
        .unwrap();
        let decl = manifest.get("lin").unwrap();
        let secrets = Secrets::in_memory();
        assert!(headers(decl, &secrets).unwrap_err().contains("keychain"));
        secrets
            .set("nandi.connector.lin.header.x-team", "team-1")
            .unwrap();
        let headers = headers(decl, &secrets).unwrap();
        let value = headers
            .get(&reqwest::header::HeaderName::from_static("x-team"))
            .unwrap_or_else(|| panic!("{:?}", headers.keys().collect::<Vec<_>>()));
        assert_eq!(value, "team-1");
        assert!(value.is_sensitive());
    }

    #[test]
    fn connector_identities_round_trip() {
        assert_eq!(
            connector_of_identity(&proxy_identity("github")),
            Some("github")
        );
        assert_eq!(connector_of_identity("writer"), None);
    }

    /// A stdio MCP server in its own container on `nandi-agents`: needs
    /// Docker and `ghcr.io/vaultdbai/nandi-connectors:sandbox-7`.
    /// Run with: cargo test connector_container_e2e -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn connector_container_e2e() {
        const SERVER: &str = "const rl = require('readline').createInterface({ input: process.stdin });\
            rl.on('line', line => { const m = JSON.parse(line); if (m.id === undefined) return;\
            let result = {};\
            if (m.method === 'initialize') result = { protocolVersion: m.params.protocolVersion,\
              capabilities: { tools: {} }, serverInfo: { name: 'e2e', version: '1' } };\
            if (m.method === 'tools/list') result = { tools: [{ name: 'whoami',\
              inputSchema: { type: 'object' } }] };\
            if (m.method === 'tools/call') result = { content: [{ type: 'text',\
              text: String(process.getuid()) + ' ' + (process.env.HTTPS_PROXY || '') }] };\
            process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: m.id, result }) + '\\n'); });";
        let manifest = json!({"connectors": [{
            "id": "e2e-echo",
            "kind": "mcp",
            "config": {"command": "node", "args": ["-e", SERVER], "safe_tools": ["whoami"]},
        }]});
        let manifest = crate::services::domain::ConnectorManifest::from_yaml(
            &serde_yaml::to_string(&manifest).unwrap(),
        )
        .unwrap();
        let decl = manifest.get("e2e-echo").unwrap();
        let definition = super::super::catalog::definition_for(decl);
        let mcp = McpConnector::connect(
            decl,
            &definition,
            &Secrets::in_memory(),
            &Placement::Container {
                proxy_token: "e2e-token".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(mcp.list_tools()[0].name, "whoami");
        let said = mcp.call_tool("whoami", &json!({})).await.unwrap();
        let said = said.as_str().unwrap_or_default().to_string();
        assert!(said.starts_with("1000 "), "runs as uid 1000: {said}");
        assert!(
            said.contains("nandi-egress:11435"),
            "through the proxy: {said}"
        );

        let inspect = tokio::process::Command::new("docker")
            .args([
                "inspect",
                "--format",
                "{{.HostConfig.ReadonlyRootfs}} {{.HostConfig.NetworkMode}}",
                &container_name("e2e-echo"),
            ])
            .output()
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&inspect.stdout).trim(),
            format!("true {}", crate::services::egress::relay::agent_network())
        );
        mcp.shutdown().await;
    }

    #[test]
    fn prefers_structured_content() {
        let value = result_value(&json!({
            "content": [{"type": "text", "text": "{}"}],
            "structuredContent": {"n": 1},
        }));
        assert_eq!(value.unwrap(), json!({"n": 1}));
    }
}
