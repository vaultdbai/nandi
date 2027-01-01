//! What can go wrong and what to do about it: the problem codes, which
//! help topic answers each, and how an error's own words pick a code.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::services::images::SandboxImage;

/// What kind of problem it is. Known fixes have a help topic
/// (`help/guide.json`, words in `locales/*`, `help.topics.<id>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ProblemCode {
    DockerNotInstalled,
    DockerNotRunning,
    ImagePullFailed,
    ImageBuildFailed,
    NetworkCreateFailed,
    PortInUse,
    NoDiskSpace,
    ContainerStartFailed,
    EgressProxyFailed,
    WebServerFailed,
    TriggerNotScheduled,
    DockerStartFailed,
    /// An agent's own image (`image:`, `base_image:`) couldn't be pulled
    /// or layered; the message says what to change
    AgentImageFailed,
    /// An installed or added MCP server didn't start; the message says
    /// what to do (sign in again, check it, or remove it)
    ConnectorFailed,
    /// A shared folder can't be bound into an agent's container: missing,
    /// or a network share Docker Desktop can't mount
    SharedFolderUnavailable,
    /// settings.yaml failed to load, so Nandi won't write over it
    SettingsUnreadable,
}

impl ProblemCode {
    /// The help topic that says how to fix it, when the fix is known
    pub fn help_topic(self) -> Option<&'static str> {
        match self {
            Self::DockerNotInstalled => Some("docker-not-installed"),
            Self::DockerNotRunning => Some("docker-not-running"),
            Self::ImagePullFailed => Some("image-pull-failed"),
            Self::NetworkCreateFailed => Some("network-create-failed"),
            Self::PortInUse => Some("port-in-use"),
            Self::NoDiskSpace => Some("no-disk-space"),
            Self::SharedFolderUnavailable => Some("shared-folder-unavailable"),
            Self::SettingsUnreadable => Some("settings-unreadable"),
            Self::ImageBuildFailed
            | Self::ContainerStartFailed
            | Self::EgressProxyFailed
            | Self::WebServerFailed
            | Self::TriggerNotScheduled
            | Self::DockerStartFailed
            | Self::AgentImageFailed
            | Self::ConnectorFailed => None,
        }
    }

    /// The more specific code the error's own words point to, if any.
    /// A site reports what it was doing (`fallback`); Docker's answer says
    /// why it failed.
    pub fn from_message(fallback: Self, message: &str) -> Self {
        let text = message.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
        if has(&["no space left", "not enough space", "disk is full"]) {
            Self::NoDiskSpace
        } else if has(&[
            "address already in use",
            "port is already allocated",
            "only one usage of each socket address",
            "os error 10048",
            "os error 98",
        ]) {
            Self::PortInUse
        } else if has(&["docker is not available", "docker is not installed"]) {
            Self::DockerNotInstalled
        } else if has(&[
            "docker isn't running",
            "docker is not running",
            "cannot connect to the docker",
            "error trying to connect",
            "the system cannot find the file specified",
            "docker_engine",
        ]) {
            Self::DockerNotRunning
        } else {
            fallback
        }
    }
}

/// A step the Try again button runs once more
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RetryAction {
    PullImage {
        image: SandboxImage,
    },
    BuildImage {
        image: SandboxImage,
    },
    /// The internal network agents run on
    AgentNetwork,
    /// The network the model gateway runs on
    HarnessNetwork,
    /// The headless browser pilot's image download
    InstallHeadlessBrowser,
}
