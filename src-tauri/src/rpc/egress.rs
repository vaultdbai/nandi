//! Egress commands: proxy status, AWS credentials and package registries.

use crate::services::domain::settings::PackageRegistries;
use crate::services::egress::host_registries::{self, HostRegistriesFound};
use crate::services::egress::registry_detect;
use crate::services::egress::registry_settings::{RegistryKind, RegistryTest};
use crate::services::egress::{self, registry_settings, EgressStatus};

super::commands! {
    fn get_egress_status(state) -> EgressStatus => egress::get_egress_status(&state).await;

    /// Stores the AWS key in the keychain; empty values remove it.
    fn set_aws_credentials(state, access_key: String, secret: String) -> () => egress::set_aws_credentials(&state, access_key, secret).await;

    /// Removes Nandi's own containers and networks, then makes the agent network and relay again. Refuses while a run is active.
    fn reset_sandbox(state) -> egress::reset::SandboxReset => egress::reset::reset_sandbox(&state).await;

    fn set_aws_region(state, region: String) -> () => egress::set_aws_region(&state, region).await;

    /// The company's Docker registry, pip index and npm registry (settings.yaml)
    fn get_package_registries(state) -> PackageRegistries => Ok(registry_settings::settings(&state));

    /// The pip, uv and npm registries this computer's own config names (`~/.npmrc`, `pip.conf`, `uv.toml`), and where each came from, plus the private Docker hosts `~/.docker/config.json` names (host names only). Never a token. Settings above it is only an override
    fn get_host_registries(state) -> HostRegistriesFound => Ok(HostRegistriesFound { docker_hosts: registry_detect::docker_hosts(), ..host_registries::describe(&host_registries::DETECTOR.detect(), &registry_settings::settings(&state)) });

    /// Saves the package registries, after checking each named Lock box entry can serve its registry
    fn set_package_registries(state, registries: PackageRegistries) -> () => registry_settings::save_settings(&state, registries).await;

    /// Tests one registry: Docker with the person's own sign-in, pip and npm through the egress proxy with the Lock box entry
    fn test_registry(state, kind: RegistryKind) -> RegistryTest => registry_settings::test_registry(&state, kind).await;

    /// Moves the pip or npm login this computer's own config holds into a new Lock box entry bound to that registry's host, and sets Settings' override to use it. The host file is not edited. The token never reaches the screen: this takes the registry, not the token
    fn move_host_registry_to_lock_box(state, kind: RegistryKind) -> registry_settings::MovedToLockBox => registry_settings::move_to_lock_box(&state, kind).await;
}
