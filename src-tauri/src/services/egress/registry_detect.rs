//! The Docker half of "what this computer already uses". npm and pip come
//! from the host finder ([`super::host_registries`]); Docker has no config
//! to find there, so the hosts are the keys of `~/.docker/config.json`
//! `auths` and `credHelpers`: the registries a person has signed in to. The
//! values (`auth`, tokens) are never read.

use std::path::PathBuf;

/// Docker hosts that are public, so "nothing to set"
const PUBLIC_DOCKER_HOSTS: &[&str] = &[
    "docker.io",
    "index.docker.io",
    "registry-1.docker.io",
    "ghcr.io",
    "public.ecr.aws",
    "mcr.microsoft.com",
];

/// A key of `auths` or `credHelpers` as a `docker login` host: no scheme, no
/// trailing slash, and the `/v1` Docker Hub suffix dropped
fn docker_host(key: &str) -> String {
    let key = key.trim();
    let key = key.split_once("://").map_or(key, |(_, rest)| rest);
    key.trim_end_matches('/')
        .trim_end_matches("/v1")
        .trim_end_matches("/v2")
        .to_string()
}

fn is_public_docker_host(host: &str) -> bool {
    let first = host.split('/').next().unwrap_or("").to_ascii_lowercase();
    PUBLIC_DOCKER_HOSTS.contains(&first.as_str())
}

/// The private registry hosts a Docker `config.json` names, in file order.
/// Only the keys of `auths` and `credHelpers` are read; no value is.
pub fn docker_hosts_from_config(text: &str) -> Vec<String> {
    let Ok(serde_json::Value::Object(config)) = serde_json::from_str::<serde_json::Value>(text)
    else {
        return Vec::new();
    };
    let mut hosts: Vec<String> = Vec::new();
    for section in ["auths", "credHelpers"] {
        let Some(serde_json::Value::Object(map)) = config.get(section) else {
            continue;
        };
        for key in map.keys() {
            let host = docker_host(key);
            if !host.is_empty() && !is_public_docker_host(&host) && !hosts.contains(&host) {
                hosts.push(host);
            }
        }
    }
    hosts
}

fn docker_config_path() -> Option<PathBuf> {
    match std::env::var_os("DOCKER_CONFIG").filter(|v| !v.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir).join("config.json")),
        None => dirs::home_dir().map(|home| home.join(".docker").join("config.json")),
    }
}

/// The private Docker registry hosts this computer has signed in to. Reads
/// `config.json` (read-only) and only its keys.
pub fn docker_hosts() -> Vec<String> {
    docker_config_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| docker_hosts_from_config(&text))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_keys_only_and_public_hosts_dropped() {
        let config = r#"{
            "auths": {
                "https://index.docker.io/v1/": {"auth": "SECRETSECRET"},
                "ghcr.io": {"auth": "SECRETSECRET"},
                "docker.art.example.com": {"auth": "SECRETSECRET", "username": "bob"}
            },
            "credHelpers": {"123.dkr.ecr.us-east-1.amazonaws.com": "ecr-login", "docker.art.example.com": "x"}
        }"#;
        let hosts = docker_hosts_from_config(config);
        assert_eq!(
            hosts,
            vec![
                "docker.art.example.com".to_string(),
                "123.dkr.ecr.us-east-1.amazonaws.com".to_string()
            ]
        );
        assert!(!format!("{hosts:?}").contains("SECRET"));
    }

    #[test]
    fn unreadable_docker_config_names_nothing() {
        assert!(docker_hosts_from_config("not json").is_empty());
        assert!(docker_hosts_from_config("[]").is_empty());
    }
}
