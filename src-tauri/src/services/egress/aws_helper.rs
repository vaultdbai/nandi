//! What an agent's container gets instead of AWS keys: generated AWS configs
//! and, for keys mode, the helper the config names as `credential_process`.
//!
//! | Mode  | Config ([`CONFIG_FILE`] / [`PROXY_CONFIG_FILE`]) | Keys in the container                       |
//! | ----- | ------------------------------------------------ | ------------------------------------------- |
//! | keys  | `credential_process` runs the helper              | none; short-lived ones fetched as needed    |
//! | proxy | `endpoint_url` is Nandi's AWS endpoint            | placeholders that only name the agent's token |
//!
//! Proxy mode's region comes from `AWS_REGION`, so one config serves every
//! agent.
//!
//! The host writes the config and the helper ([`install`]) to one folder,
//! `~/.nandi/local/aws-helper/`, and binds it read-only at [`MOUNT`]. The
//! SDK runs `/bin/sh /agent/aws/nandi-aws-creds`, which asks the host's
//! `GET /aws/credentials` (`aws_credentials`) for keys scoped to the agent's
//! grants. Nothing in the folder is secret, so every keys-mode agent shares
//! it. The home directory is an empty tmpfs Docker can't seed, and a
//! corporate `~/.aws/config` (with its own `credential_process` lines) is
//! never mounted, which is why the config goes here.
//!
//! The helper is a POSIX `sh` launcher and a standard-library Python script:
//! every Nandi image has Python 3.10 or later (`images::layer`), and nothing
//! is built or added to a company's image.

use std::path::{Path, PathBuf};

use super::aws_sigv4_proxy::ROUTE;
use super::relay::{RELAY_HOST, RELAY_PORT};
use crate::services::repos::fs_atomic::write_if_changed;
use crate::utils::nandi_config;

/// Where the folder appears in the container
pub const MOUNT: &str = "/agent/aws";
/// The config file a keys-mode container's SDK reads (`AWS_CONFIG_FILE`)
pub const CONFIG_FILE: &str = "/agent/aws/config";
/// The config file a proxy-mode container's SDK reads
pub const PROXY_CONFIG_FILE: &str = "/agent/aws/proxy-config";

const LAUNCHER_NAME: &str = "nandi-aws-creds";
const SCRIPT_NAME: &str = "nandi-aws-creds.py";
const CONFIG_NAME: &str = "config";
const PROXY_CONFIG_NAME: &str = "proxy-config";
const LAUNCHER: &str = include_str!("../../../../runtimes/nandi-aws-creds/nandi-aws-creds");
const SCRIPT: &str = include_str!("../../../../runtimes/nandi-aws-creds/nandi-aws-creds.py");

/// The host folder that holds the helper and the config
pub fn host_dir() -> Result<PathBuf, String> {
    Ok(nandi_config::local_dir()?.join("aws-helper"))
}

/// The AWS config for a keys-mode container. Keys-only: the one profile
/// runs the helper. Nothing of the host's profiles, SSO settings or
/// `credential_process` lines goes in.
pub fn container_config_text() -> String {
    format!(
        "# Written by Nandi for this agent. Don't edit: it is rewritten at each start.\n\
         # No AWS keys are stored in this container. The SDK asks Nandi on the host\n\
         # for short-lived keys, limited to what this agent's AWS settings allow.\n\
         [default]\n\
         credential_process = /bin/sh {MOUNT}/{LAUNCHER_NAME}\n\
         retry_mode = standard\n\
         max_attempts = 10\n"
    )
}

/// Nandi's AWS endpoint as a container reaches it, through the relay:
/// `http://nandi-egress:11435/aws/sigv4` (`aws_sigv4_proxy`)
pub fn endpoint_url() -> String {
    format!("http://{RELAY_HOST}:{RELAY_PORT}{ROUTE}")
}

/// The AWS config for a proxy-mode container: every call goes to Nandi's
/// endpoint. S3 addresses buckets in the path (the endpoint has one host),
/// and sends whole bodies: no checksum trailers or multipart uploads, which
/// the endpoint doesn't take.
pub fn proxy_config_text() -> String {
    let endpoint = endpoint_url();
    format!(
        "# Written by Nandi for this agent. Don't edit: it is rewritten at each start.\n\
         # The AWS keys in this container are placeholders: they only tell Nandi which\n\
         # agent signed a call. Nandi checks each call against this agent's AWS\n\
         # settings, asks the person before changes, and signs it again with\n\
         # short-lived keys. The region is AWS_REGION.\n\
         # S3 goes by path (path style): set forcePathStyle (JS v3), UsePathStyle\n\
         # (Go v2) or forcePathStyle(true) (Java v2) where an SDK doesn't read this\n\
         # file. One request carries at most 32 MiB: no multipart uploads.\n\
         [default]\n\
         endpoint_url = {endpoint}\n\
         retry_mode = standard\n\
         max_attempts = 10\n\
         request_checksum_calculation = when_required\n\
         response_checksum_validation = when_required\n\
         s3 =\n  \
           addressing_style = path\n  \
           multipart_threshold = 32MB\n"
    )
}

/// Writes the helper and the configs to `dir`, each only when it changed.
/// Line endings are `\n` whatever the source files were checked out with: a
/// `\r` after the shebang stops `sh` from starting the helper.
pub fn install(dir: &Path) -> Result<(), String> {
    let files = [
        (LAUNCHER_NAME, LAUNCHER.replace("\r\n", "\n")),
        (SCRIPT_NAME, SCRIPT.replace("\r\n", "\n")),
        (CONFIG_NAME, container_config_text()),
        (PROXY_CONFIG_NAME, proxy_config_text()),
    ];
    for (name, text) in files {
        let path = dir.join(name);
        write_if_changed(&path, text.as_bytes())
            .map_err(|e| format!("Couldn't write the AWS helper file {}: {e}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_the_helper_and_the_config_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("aws-helper");
        install(&dir).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "config",
                "nandi-aws-creds",
                "nandi-aws-creds.py",
                "proxy-config"
            ]
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("config")).unwrap(),
            container_config_text()
        );
        for name in [LAUNCHER_NAME, SCRIPT_NAME] {
            let text = std::fs::read_to_string(dir.join(name)).unwrap();
            assert!(!text.contains('\r'), "{name} has CR line endings");
        }
        assert!(std::fs::read_to_string(dir.join(LAUNCHER_NAME))
            .unwrap()
            .starts_with("#!/bin/sh\n"));

        // A second start leaves the files alone
        let before = std::fs::metadata(dir.join("config"))
            .unwrap()
            .modified()
            .unwrap();
        install(&dir).unwrap();
        let after = std::fs::metadata(dir.join("config"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn generated_config_has_no_host_credential_process() {
        let config = container_config_text();
        // Exactly one: the helper, run through sh (no exec bit needed)
        let processes: Vec<&str> = config
            .lines()
            .filter(|line| line.trim_start().starts_with("credential_process"))
            .collect();
        assert_eq!(
            processes,
            ["credential_process = /bin/sh /agent/aws/nandi-aws-creds"]
        );
        for host_setting in [
            "sso_",
            "source_profile",
            "role_arn",
            "aws_access_key_id",
            "aws_secret_access_key",
            "aws_session_token",
            "web_identity",
        ] {
            assert!(!config.contains(host_setting), "{host_setting}: {config}");
        }
        assert!(config.contains("[default]") && !config.contains("[profile "));
        assert!(config.contains("retry_mode = standard"));
        assert!(config.contains("max_attempts = 10"));
        // The one place the helper path is spelled
        assert!(CONFIG_FILE.starts_with(MOUNT));
    }

    #[test]
    fn proxy_config_points_at_nandi_with_path_style_s3() {
        let config = proxy_config_text();
        assert_eq!(endpoint_url(), "http://nandi-egress:11435/aws/sigv4");
        assert!(config.contains("[default]\nendpoint_url = http://nandi-egress:11435/aws/sigv4\n"));
        // S3's settings nest under `s3 =`, each line indented
        assert!(
            config.ends_with("s3 =\n  addressing_style = path\n  multipart_threshold = 32MB\n"),
            "{config}"
        );
        for setting in [
            "retry_mode = standard",
            "max_attempts = 10",
            "request_checksum_calculation = when_required",
        ] {
            assert!(config.contains(setting), "{setting}: {config}");
        }
        // Nothing that holds or fetches a key
        for key_setting in [
            "credential_process",
            "aws_access_key_id",
            "aws_secret_access_key",
            "aws_session_token",
            "sso_",
            "role_arn",
        ] {
            assert!(!config.contains(key_setting), "{key_setting}: {config}");
        }
        assert!(
            PROXY_CONFIG_FILE.ends_with(PROXY_CONFIG_NAME) && PROXY_CONFIG_FILE.starts_with(MOUNT)
        );
    }

    #[test]
    fn the_helper_never_goes_through_a_proxy_and_stays_standard_library() {
        assert!(SCRIPT.contains("ProxyHandler({})"));
        assert!(SCRIPT.contains("timeout=TIMEOUT_SECONDS") && SCRIPT.contains("= 30"));
        for line in SCRIPT.lines().filter(|l| l.starts_with("import ")) {
            let module = line
                .trim_start_matches("import ")
                .split('.')
                .next()
                .unwrap();
            assert!(
                ["json", "os", "sys", "urllib"].contains(&module),
                "{line} is not what the helper may use"
            );
        }
        // The launcher tries python3, then python
        assert!(LAUNCHER.contains("for python in python3 python"));
    }
}
