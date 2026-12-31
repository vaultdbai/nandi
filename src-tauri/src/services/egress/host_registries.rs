//! Finds this computer's own npm, pip and uv registry config, so a person
//! whose machine already works with the company's Artifactory needs no setup
//! in Nandi. Settings › Package registries is only an override
//! ([`HostRegistries::effective`]).
//!
//! The parsing is pure and lives in [`crate::services::domain::host_registries`].
//! This module knows where the files are, reads them, and keeps the result
//! until a file's modified time changes, so a token a login command rewrote
//! every few hours is picked up without restarting an agent.
//!
//! Where it looks, first match wins:
//!
//! | Tool | Environment                                       | User file                  | Global file                  |
//! | ---- | ------------------------------------------------- | -------------------------- | ---------------------------- |
//! | npm  | `NPM_CONFIG_REGISTRY`, `NPM_CONFIG_USERCONFIG`    | `~/.npmrc`                 | `<prefix>/etc/npmrc`         |
//! | pip  | `PIP_INDEX_URL`, `PIP_CERT`, `PIP_CONFIG_FILE`    | per OS (`pip.conf`/`pip.ini`) | per OS                    |
//! | uv   |                                                   | `~/.config/uv/uv.toml`     | `/etc/uv/uv.toml`            |
//!
//! A login found here never leaves the host: the proxy sends it to its own
//! registry over https ([`super::registry_proxy`]). Project files in a repo
//! are not read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::Serialize;
use specta::Type;

use crate::services::domain::host_registries::{
    netrc_login, parse_npmrc, parse_pip_conf, parse_uv_toml, HostRegistries, HostUpstream,
    NpmHostConfig, PipHostConfig, Sourced,
};

/// The operating systems whose config folders differ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    Mac,
    Linux,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Linux
        }
    }
}

/// The files to read, in precedence order, for each tool
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Candidates {
    pub npm: Vec<PathBuf>,
    pub pip: Vec<PathBuf>,
    pub uv: Vec<PathBuf>,
    pub netrc: Vec<PathBuf>,
}

fn var(env: &HashMap<String, String>, name: &str) -> Option<PathBuf> {
    env.get(name)
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Where each tool's config files are on `os` (pure: nothing is read)
pub fn candidates(os: Os, env: &HashMap<String, String>, home: Option<&Path>) -> Candidates {
    let in_home = |parts: &[&str]| {
        home.map(|home| {
            parts
                .iter()
                .fold(home.to_path_buf(), |p, part| p.join(part))
        })
    };
    let mut out = Candidates::default();

    // npm
    out.npm.extend(
        var(env, "NPM_CONFIG_USERCONFIG")
            .into_iter()
            .chain(in_home(&[".npmrc"])),
    );
    out.npm.extend(var(env, "NPM_CONFIG_GLOBALCONFIG"));
    let prefix = var(env, "NPM_CONFIG_PREFIX").or_else(|| var(env, "PREFIX"));
    match (os, prefix) {
        (_, Some(prefix)) => out.npm.push(prefix.join("etc").join("npmrc")),
        (Os::Windows, None) => out
            .npm
            .extend(var(env, "APPDATA").map(|dir| dir.join("npm").join("etc").join("npmrc"))),
        (Os::Mac, None) => out.npm.extend([
            PathBuf::from("/opt/homebrew/etc/npmrc"),
            PathBuf::from("/usr/local/etc/npmrc"),
        ]),
        (Os::Linux, None) => out.npm.extend([
            PathBuf::from("/usr/local/etc/npmrc"),
            PathBuf::from("/etc/npmrc"),
        ]),
    }

    // pip: PIP_CONFIG_FILE first, then the user's files, then the global ones
    out.pip
        .extend(var(env, "PIP_CONFIG_FILE").filter(|p| p != Path::new("os.devnull")));
    match os {
        Os::Windows => {
            out.pip
                .extend(var(env, "APPDATA").map(|d| d.join("pip").join("pip.ini")));
            out.pip.extend(in_home(&["pip", "pip.ini"]));
            out.pip
                .extend(var(env, "PROGRAMDATA").map(|d| d.join("pip").join("pip.ini")));
        }
        Os::Mac => {
            out.pip.extend(in_home(&[
                "Library",
                "Application Support",
                "pip",
                "pip.conf",
            ]));
            out.pip.extend(in_home(&[".config", "pip", "pip.conf"]));
            out.pip.extend(in_home(&[".pip", "pip.conf"]));
            out.pip
                .push(PathBuf::from("/Library/Application Support/pip/pip.conf"));
        }
        Os::Linux => {
            out.pip.extend(in_home(&[".config", "pip", "pip.conf"]));
            out.pip.extend(in_home(&[".pip", "pip.conf"]));
            out.pip.push(PathBuf::from("/etc/xdg/pip/pip.conf"));
            out.pip.push(PathBuf::from("/etc/pip.conf"));
        }
    }

    // uv
    match os {
        Os::Windows => {
            out.uv
                .extend(var(env, "APPDATA").map(|d| d.join("uv").join("uv.toml")));
            out.uv
                .extend(var(env, "PROGRAMDATA").map(|d| d.join("uv").join("uv.toml")));
        }
        _ => {
            out.uv.extend(
                var(env, "XDG_CONFIG_HOME")
                    .map(|d| d.join("uv").join("uv.toml"))
                    .or_else(|| in_home(&[".config", "uv", "uv.toml"])),
            );
            out.uv.push(PathBuf::from("/etc/uv/uv.toml"));
        }
    }

    // pip reads the user's .netrc for index logins
    out.netrc.extend(in_home(&[if os == Os::Windows {
        "_netrc"
    } else {
        ".netrc"
    }]));
    out
}

/// A path as people know it: the home folder as `~`
fn label(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) => format!("~/{}", rest.to_string_lossy().replace('\\', "/")),
        None => path.to_string_lossy().into_owned(),
    }
}

/// What reading one file gave
pub enum Read {
    Text(String),
    Missing,
    /// Exists but can't be read (permissions)
    Unreadable,
}

/// Finds the registries `candidates` and `env` name, reading each file
/// through `read` (pure over it, so tests need no disk)
pub fn detect_with(
    candidates: &Candidates,
    env: &HashMap<String, String>,
    home: Option<&Path>,
    read: &dyn Fn(&Path) -> Read,
) -> HostRegistries {
    let mut notes = Vec::new();
    let mut load = |path: &Path| -> Option<(String, String)> {
        match read(path) {
            Read::Text(text) => Some((label(path, home), text)),
            Read::Missing => None,
            Read::Unreadable => {
                notes.push(format!(
                    "Nandi couldn't read {}. Check its permissions, or set the registry in Settings.",
                    label(path, home)
                ));
                None
            }
        }
    };

    // npm
    let mut npm = NpmHostConfig::from_env(env);
    for path in &candidates.npm {
        if let Some((source, text)) = load(path) {
            npm = npm.over(parse_npmrc(&text, &source, env));
        }
    }
    let (npm_upstream, npm_scopes) = npm.upstreams();

    // pip, then uv for the index pip doesn't name
    let mut pip = PipHostConfig::from_env(env);
    for path in &candidates.pip {
        if let Some((source, text)) = load(path) {
            pip = pip.over(parse_pip_conf(&text, &source));
        }
    }
    let mut pip_upstream = pip.index_url.clone();
    if pip_upstream.is_none() {
        pip_upstream = candidates
            .uv
            .iter()
            .filter_map(|path| load(path))
            .find_map(|(source, text)| parse_uv_toml(&text, &source));
    }
    // A login that isn't in the URL may be in ~/.netrc
    if let Some(upstream) = pip_upstream.as_mut().filter(|u| u.credential.is_none()) {
        if let Some(host) = reqwest::Url::parse(&upstream.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
        {
            upstream.credential = candidates
                .netrc
                .iter()
                .filter_map(|path| load(path))
                .find_map(|(source, text)| netrc_login(&text, &host, &source));
        }
    }

    let ca_file = host_ca_file(&npm, &pip, env, home, &mut notes);
    notes.extend(npm.warnings);
    notes.extend(pip.warnings);
    if !pip.extra_index_urls.is_empty() {
        notes.push(
            "pip's extra-index-url is found but not used yet: Nandi sends pip to the main index only"
                .to_string(),
        );
    }
    notes.sort();
    notes.dedup();
    HostRegistries {
        npm: npm_upstream,
        npm_scopes,
        pip: pip_upstream,
        ca_file,
        notes,
    }
}

/// The CA file the host's config names: npm's `cafile`, else pip's `cert`,
/// else `SSL_CERT_FILE` (what uv reads). One file goes into containers, so
/// when two differ the first wins and `notes` says so. A relative path is
/// not guessed at.
fn host_ca_file(
    npm: &NpmHostConfig,
    pip: &PipHostConfig,
    env: &HashMap<String, String>,
    home: Option<&Path>,
    notes: &mut Vec<String>,
) -> Option<Sourced> {
    let from_env = env
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("SSL_CERT_FILE"))
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
        .map(|value| Sourced {
            value: value.to_string(),
            source: "the SSL_CERT_FILE variable".to_string(),
        });
    let named: Vec<Sourced> = [npm.cafile.clone(), pip.cert.clone(), from_env]
        .into_iter()
        .flatten()
        .filter_map(|ca| {
            let path = match (ca.value.strip_prefix("~/"), home) {
                (Some(rest), Some(home)) => home.join(rest),
                _ => PathBuf::from(&ca.value),
            };
            // A `/path` is full on every system Nandi reads a config from
            if path.is_absolute() || path.to_string_lossy().starts_with('/') {
                Some(Sourced {
                    value: path.to_string_lossy().into_owned(),
                    source: ca.source,
                })
            } else {
                notes.push(format!(
                    "The CA file '{}' (from {}) isn't a full path. Set it in Settings.",
                    ca.value, ca.source
                ));
                None
            }
        })
        .collect();
    let first = named.first()?.clone();
    if named.iter().any(|other| other.value != first.value) {
        notes.push(format!(
            "npm, pip and uv name different CA files. Nandi uses the one from {}.",
            first.source
        ));
    }
    Some(first)
}

/// Reads the real files, keeping the result until a file or a relevant
/// variable changes
pub struct Detector {
    cache: Mutex<Option<(Stamp, Arc<HostRegistries>)>>,
}

/// What the result depends on: each candidate file's modified time, and
/// the environment's values
type Stamp = (Vec<Option<SystemTime>>, Vec<(String, String)>);

/// The variables whose values change what is found
const WATCHED: &[&str] = &[
    "NPM_CONFIG_REGISTRY",
    "NPM_CONFIG_USERCONFIG",
    "NPM_CONFIG_GLOBALCONFIG",
    "NPM_CONFIG_PREFIX",
    "NPM_CONFIG_CAFILE",
    "PREFIX",
    "PIP_INDEX_URL",
    "PIP_EXTRA_INDEX_URL",
    "PIP_CERT",
    "SSL_CERT_FILE",
    "PIP_CONFIG_FILE",
];

impl Detector {
    pub const fn new() -> Self {
        Self {
            cache: Mutex::new(None),
        }
    }

    /// The registries this computer's config names now
    pub fn detect(&self) -> Arc<HostRegistries> {
        let env: HashMap<String, String> = std::env::vars().collect();
        let home = dirs::home_dir();
        let found = candidates(Os::current(), &env, home.as_deref());
        let files: Vec<&PathBuf> = [&found.npm, &found.pip, &found.uv, &found.netrc]
            .into_iter()
            .flatten()
            .collect();
        let stamp: Stamp = (
            files
                .iter()
                .map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
                .collect(),
            WATCHED
                .iter()
                .filter_map(|name| {
                    env.iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(name))
                        .map(|(k, v)| (k.clone(), v.clone()))
                })
                .collect(),
        );
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((seen, found)) = cache.as_ref() {
            if *seen == stamp {
                return found.clone();
            }
        }
        let detected = Arc::new(detect_with(&found, &env, home.as_deref(), &read_config));
        *cache = Some((stamp, detected.clone()));
        detected
    }
}

/// The largest config file read. Real ones are a few hundred bytes.
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// Reads one config file: a regular file only (never a pipe or device,
/// which could block every proxy request) and at most [`MAX_CONFIG_BYTES`]
fn read_config(path: &Path) -> Read {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Read::Missing,
        Err(_) => Read::Unreadable,
        Ok(meta) if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES => Read::Unreadable,
        Ok(_) => match std::fs::read_to_string(path) {
            Ok(text) => Read::Text(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Read::Missing,
            Err(_) => Read::Unreadable,
        },
    }
}

impl Default for Detector {
    fn default() -> Self {
        Self::new()
    }
}

/// The process's detector
pub static DETECTOR: Detector = Detector::new();

/// Whether a login was found with a registry
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum FoundCredential {
    /// The file holds none: the registry is used without one
    None,
    /// A token or login is used by Nandi's proxy only
    Used,
}

/// One registry found on this computer, for Settings. Never the credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FoundRegistry {
    /// `pip` or `npm`
    pub kind: String,
    /// The URL, without user info
    pub url: String,
    /// The file it came from, like `~/.npmrc`
    pub source: String,
    pub credential: FoundCredential,
    /// Where the login came from, when there is one
    pub credential_source: Option<String>,
    /// Whether it is in effect: the Settings override isn't set
    pub in_effect: bool,
}

/// What Settings shows about this computer's own registry config
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HostRegistriesFound {
    pub registries: Vec<FoundRegistry>,
    /// `@scope` names found, for npm
    pub npm_scopes: Vec<String>,
    /// Private registry hosts this computer has signed in to with `docker login`
    /// (the keys of `~/.docker/config.json`, never a value). Filled by the
    /// command, not by [`describe`]
    pub docker_hosts: Vec<String>,
    /// Found but not used, or not readable, in words
    pub notes: Vec<String>,
    /// The company CA file in effect (slice 2.9i), and why it isn't used, if it isn't
    pub company_ca: Option<super::company_ca::FoundCa>,
}

/// What `found` holds, as Settings shows it, given the override in `over`
pub fn describe(
    found: &HostRegistries,
    over: &crate::services::domain::settings::PackageRegistries,
) -> HostRegistriesFound {
    let one = |kind: &str, upstream: &HostUpstream, overridden: bool| FoundRegistry {
        kind: kind.to_string(),
        url: upstream.url.clone(),
        source: upstream.source.clone(),
        credential: if upstream.credential.is_some() {
            FoundCredential::Used
        } else {
            FoundCredential::None
        },
        credential_source: upstream.credential.as_ref().map(|c| c.source.clone()),
        in_effect: !overridden,
    };
    HostRegistriesFound {
        registries: [
            found
                .pip
                .as_ref()
                .map(|u| one("pip", u, over.pip.is_some())),
            found
                .npm
                .as_ref()
                .map(|u| one("npm", u, over.npm.is_some())),
        ]
        .into_iter()
        .flatten()
        .collect(),
        npm_scopes: found.npm_scopes.keys().cloned().collect(),
        notes: found.notes.clone(),
        docker_hosts: Vec::new(),
        company_ca: super::company_ca::describe(found, over),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::domain::host_registries::HostSecret;
    use crate::services::domain::settings::PackageRegistries;

    const TOKEN: &str = "NPM-TOKEN-0123456789";

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn files(pairs: &[(&str, &str)]) -> HashMap<PathBuf, String> {
        pairs
            .iter()
            .map(|(p, t)| (PathBuf::from(p), t.to_string()))
            .collect()
    }

    fn reader(files: HashMap<PathBuf, String>) -> impl Fn(&Path) -> Read {
        move |path| match files.get(path) {
            Some(text) => Read::Text(text.clone()),
            None => Read::Missing,
        }
    }

    #[test]
    fn each_operating_system_has_its_own_paths() {
        let home = Path::new("/home/me");
        let linux = candidates(Os::Linux, &HashMap::new(), Some(home));
        assert_eq!(
            linux.pip,
            [
                home.join(".config/pip/pip.conf"),
                home.join(".pip/pip.conf"),
                PathBuf::from("/etc/xdg/pip/pip.conf"),
                PathBuf::from("/etc/pip.conf"),
            ]
        );
        assert_eq!(linux.npm[0], home.join(".npmrc"));
        assert_eq!(
            linux.uv,
            [
                home.join(".config/uv/uv.toml"),
                PathBuf::from("/etc/uv/uv.toml")
            ]
        );
        assert_eq!(linux.netrc, [home.join(".netrc")]);

        let mac = candidates(Os::Mac, &HashMap::new(), Some(home));
        assert_eq!(
            mac.pip[0],
            home.join("Library/Application Support/pip/pip.conf")
        );
        assert_eq!(
            mac.pip.last().unwrap(),
            Path::new("/Library/Application Support/pip/pip.conf")
        );

        let win_env = env(&[
            ("APPDATA", "C:/Users/me/AppData/Roaming"),
            ("PROGRAMDATA", "C:/ProgramData"),
        ]);
        let windows = candidates(Os::Windows, &win_env, Some(Path::new("C:/Users/me")));
        assert_eq!(
            windows.pip[0],
            PathBuf::from("C:/Users/me/AppData/Roaming")
                .join("pip")
                .join("pip.ini")
        );
        assert_eq!(
            windows.pip[1],
            PathBuf::from("C:/Users/me").join("pip").join("pip.ini")
        );
        assert_eq!(
            windows.pip[2],
            PathBuf::from("C:/ProgramData").join("pip").join("pip.ini")
        );
        assert_eq!(windows.netrc, [PathBuf::from("C:/Users/me/_netrc")]);
    }

    #[test]
    fn pip_config_file_and_npm_userconfig_come_first() {
        let e = env(&[
            ("PIP_CONFIG_FILE", "/x/pip.conf"),
            ("NPM_CONFIG_USERCONFIG", "/x/npmrc"),
        ]);
        let c = candidates(Os::Linux, &e, Some(Path::new("/home/me")));
        assert_eq!(c.pip[0], PathBuf::from("/x/pip.conf"));
        assert_eq!(c.npm[0], PathBuf::from("/x/npmrc"));
        let off = candidates(Os::Linux, &env(&[("PIP_CONFIG_FILE", "os.devnull")]), None);
        assert!(off.pip.iter().all(|p| p != Path::new("os.devnull")));
    }

    #[test]
    fn finds_npm_and_pip_with_their_logins() {
        let home = Path::new("/home/me");
        let c = candidates(Os::Linux, &HashMap::new(), Some(home));
        let f = files(&[
            (
                "/home/me/.npmrc",
                &format!("registry=https://art.example.com/api/npm/npm/\n//art.example.com/api/npm/npm/:_authToken={TOKEN}\n"),
            ),
            (
                "/home/me/.config/pip/pip.conf",
                "[global]\nindex-url = https://art.example.com/api/pypi/pypi/simple\n",
            ),
            ("/home/me/.netrc", "machine art.example.com login alice password s3cret\n"),
        ]);
        let found = detect_with(&c, &HashMap::new(), Some(home), &reader(f));
        let npm = found.npm.unwrap();
        assert_eq!(npm.source, "~/.npmrc");
        assert_eq!(
            npm.credential.unwrap().secret,
            HostSecret::Token(TOKEN.to_string())
        );
        let pip = found.pip.unwrap();
        assert_eq!(pip.source, "~/.config/pip/pip.conf");
        assert_eq!(pip.credential.unwrap().source, "~/.netrc");
    }

    #[test]
    fn a_ca_file_is_found_from_npm_pip_or_uv() {
        let home = Path::new("/home/me");
        let c = candidates(Os::Linux, &HashMap::new(), Some(home));
        let npm = files(&[("/home/me/.npmrc", "cafile=~/certs/company.pem\n")]);
        let found = detect_with(&c, &HashMap::new(), Some(home), &reader(npm));
        let ca = found.ca_file.unwrap();
        assert_eq!(ca.source, "~/.npmrc");
        assert!(
            ca.value
                .replace('\\', "/")
                .ends_with("/home/me/certs/company.pem"),
            "{}",
            ca.value
        );

        let pip = files(&[(
            "/home/me/.config/pip/pip.conf",
            "[global]\ncert = /etc/ssl/pip-ca.pem\n",
        )]);
        let found = detect_with(&c, &HashMap::new(), Some(home), &reader(pip));
        assert_eq!(found.ca_file.unwrap().value, "/etc/ssl/pip-ca.pem");

        // What uv reads: the process's own SSL_CERT_FILE
        let uv = env(&[("SSL_CERT_FILE", "/etc/ssl/uv-ca.pem")]);
        let found = detect_with(&c, &uv, Some(home), &reader(HashMap::new()));
        let ca = found.ca_file.unwrap();
        assert_eq!(ca.value, "/etc/ssl/uv-ca.pem");
        assert_eq!(ca.source, "the SSL_CERT_FILE variable");

        let none = detect_with(&c, &HashMap::new(), Some(home), &reader(HashMap::new()));
        assert!(none.ca_file.is_none());
    }

    #[test]
    fn two_different_ca_files_say_which_is_used_and_a_relative_one_is_refused() {
        let home = Path::new("/home/me");
        let c = candidates(Os::Linux, &HashMap::new(), Some(home));
        let both = files(&[
            ("/home/me/.npmrc", "cafile=/etc/ssl/npm-ca.pem\n"),
            (
                "/home/me/.config/pip/pip.conf",
                "[global]\ncert = /etc/ssl/pip-ca.pem\n",
            ),
        ]);
        let found = detect_with(&c, &HashMap::new(), Some(home), &reader(both));
        assert_eq!(found.ca_file.unwrap().value, "/etc/ssl/npm-ca.pem");
        assert!(
            found.notes.iter().any(|n| n.contains("different CA files")),
            "{:?}",
            found.notes
        );

        let relative = files(&[("/home/me/.npmrc", "cafile=certs/company.pem\n")]);
        let found = detect_with(&c, &HashMap::new(), Some(home), &reader(relative));
        assert!(found.ca_file.is_none());
        assert!(
            found.notes.iter().any(|n| n.contains("isn't a full path")),
            "{:?}",
            found.notes
        );
    }

    #[test]
    fn uv_is_used_when_pip_names_no_index() {
        let home = Path::new("/home/me");
        let c = candidates(Os::Linux, &HashMap::new(), Some(home));
        let f = files(&[(
            "/home/me/.config/uv/uv.toml",
            "[[index]]\nurl=\"https://u.example.com/simple\"\ndefault=true\n",
        )]);
        let found = detect_with(&c, &HashMap::new(), Some(home), &reader(f));
        assert_eq!(found.pip.unwrap().url, "https://u.example.com/simple");
        assert!(found.npm.is_none());
    }

    #[test]
    fn environment_beats_files() {
        let home = Path::new("/home/me");
        let e = env(&[
            ("NPM_CONFIG_REGISTRY", "https://env.example.com/"),
            ("PIP_INDEX_URL", "https://pipenv.example.com/simple"),
        ]);
        let c = candidates(Os::Linux, &e, Some(home));
        let f = files(&[
            ("/home/me/.npmrc", "registry=https://file.example.com/\n"),
            (
                "/home/me/.config/pip/pip.conf",
                "[global]\nindex-url=https://file.example.com/simple\n",
            ),
        ]);
        let found = detect_with(&c, &e, Some(home), &reader(f));
        assert_eq!(found.npm.unwrap().url, "https://env.example.com/");
        assert_eq!(found.pip.unwrap().url, "https://pipenv.example.com/simple");
    }

    #[test]
    fn an_unreadable_file_is_said_and_the_rest_still_works() {
        let c = Candidates {
            npm: vec![
                PathBuf::from("/etc/npmrc"),
                PathBuf::from("/home/me/.npmrc"),
            ],
            ..Candidates::default()
        };
        let read = |path: &Path| {
            if path == Path::new("/etc/npmrc") {
                Read::Unreadable
            } else {
                Read::Text("registry=https://a.example.com/\n".into())
            }
        };
        let found = detect_with(&c, &HashMap::new(), None, &read);
        assert_eq!(found.npm.unwrap().url, "https://a.example.com/");
        assert_eq!(found.notes.len(), 1);
        assert!(found.notes[0].contains("couldn't read /etc/npmrc"));
    }

    #[test]
    fn extra_index_urls_are_noted_and_nothing_secret_reaches_settings() {
        let c = Candidates {
            pip: vec![PathBuf::from("/p")],
            ..Candidates::default()
        };
        let f = files(&[(
            "/p",
            &format!("[global]\nindex-url=https://u:{TOKEN}@a.example.com/simple\nextra-index-url=https://b.example.com/simple\n"),
        )]);
        let found = detect_with(&c, &HashMap::new(), None, &reader(f));
        assert!(found.notes.iter().any(|n| n.contains("extra-index-url")));
        let shown = describe(&found, &PackageRegistries::default());
        let json = format!("{shown:?}");
        assert!(!json.contains(TOKEN), "{json}");
        assert_eq!(shown.registries[0].credential, FoundCredential::Used);
        assert!(shown.registries[0].in_effect);
        assert!(!shown.registries[0].url.contains('@'));
    }

    #[test]
    fn only_small_regular_files_are_read() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(read_config(dir.path()), Read::Unreadable));
        assert!(matches!(
            read_config(&dir.path().join("none")),
            Read::Missing
        ));
        let big = dir.path().join("big");
        std::fs::write(&big, vec![b'#'; MAX_CONFIG_BYTES as usize + 1]).unwrap();
        assert!(matches!(read_config(&big), Read::Unreadable));
        let small = dir.path().join("npmrc");
        std::fs::write(&small, "registry=https://a.example.com/\n").unwrap();
        assert!(matches!(read_config(&small), Read::Text(_)));
    }

    #[test]
    fn a_file_that_changes_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let npmrc = dir.path().join("npmrc");
        std::fs::write(&npmrc, "registry=https://one.example.com/\n").unwrap();
        // Through the pure path with real files: the stamp changes with the mtime
        let read = |p: &Path| match std::fs::read_to_string(p) {
            Ok(t) => Read::Text(t),
            Err(_) => Read::Missing,
        };
        let c = Candidates {
            npm: vec![npmrc.clone()],
            ..Candidates::default()
        };
        let first = detect_with(&c, &HashMap::new(), None, &read);
        assert_eq!(first.npm.unwrap().url, "https://one.example.com/");
        std::fs::write(&npmrc, "registry=https://two.example.com/\n").unwrap();
        let second = detect_with(&c, &HashMap::new(), None, &read);
        assert_eq!(second.npm.unwrap().url, "https://two.example.com/");
    }
}
