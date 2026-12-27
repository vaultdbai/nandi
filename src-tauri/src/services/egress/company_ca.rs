//! The company CA for package registries (slice 2.9i). When the host's npm,
//! pip or uv config names a CA file (or Settings does), and a registry is in
//! effect:
//!
//! - the egress proxy trusts it for the registry's own https hop
//!   ([`client`]);
//! - containers that get the registry environment get it read-only at
//!   [`TARGET`], `NODE_EXTRA_CA_CERTS` points at it ([`super::proxy_env`]),
//!   and the images' entrypoint joins it with the system bundle in the home
//!   tmpfs, where [`ContainerCa::bundle_env`] points curl, Python and git.
//!
//! The file is read on the host and checked ([`company_ca::check_pem`]):
//! certificates only, so a private key is never copied into a container.
//! Containers get a copy Nandi wrote of the certificates it checked (no
//! other text from the file), never the person's own file, so the file
//! can't change between the check and the mount. Nandi sets these variables itself, so an agent still can't
//! (`agent::TLS_ENV`).

use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

use crate::services::domain::company_ca;
use crate::services::domain::host_registries::HostRegistries;
use crate::services::domain::settings::PackageRegistries;

/// Where the checked CA appears in a container
pub const TARGET: &str = "/etc/nandi/company-ca.pem";
/// The script Nandi's images run first: it joins the CA with the system
/// bundle (`runtimes/*/company-ca.sh`), then runs the command
pub const JOIN_SCRIPT: &str = "/opt/nandi/company-ca.sh";
/// The joined bundle (system roots plus the company CA), made by the image's
/// entrypoint under the container's home
const BUNDLE_IN_HOME: &str = ".nandi/ca-bundle.pem";

/// A CA file that passed the check
#[derive(Debug, PartialEq, Eq)]
pub struct CompanyCa {
    /// The file it was read from
    pub path: String,
    /// Its certificates, written again by the check (no other text)
    pub pem: Vec<u8>,
}

/// Reads and checks the CA file at `path` (a full path: the finder and
/// Settings give no `~`)
pub fn load(path: &str) -> Result<CompanyCa, String> {
    let pem = read(path)?;
    // Only the checked certificates go on, never the file's own bytes
    let pem = company_ca::check_pem(&pem)
        .map_err(|why| format!("The CA file {path} can't be used. {why}"))?;
    Ok(CompanyCa {
        path: path.to_string(),
        pem,
    })
}

/// The bytes of the file at `path`: a regular file, at most one byte past
/// [`company_ca::MAX_BYTES`], so a huge file isn't loaded
fn read(path: &str) -> Result<Vec<u8>, String> {
    use std::io::Read as _;

    let file = std::path::Path::new(path);
    let metadata =
        std::fs::metadata(file).map_err(|e| format!("Nandi can't read the CA file {path}: {e}"))?;
    if !metadata.is_file() {
        return Err(format!("The CA file {path} isn't a file"));
    }
    let mut pem = Vec::new();
    std::fs::File::open(file)
        .and_then(|f| {
            f.take(company_ca::MAX_BYTES as u64 + 1)
                .read_to_end(&mut pem)
        })
        .map_err(|e| format!("Nandi can't read the CA file {path}: {e}"))?;
    Ok(pem)
}

/// Checks a CA file named in Settings before it is saved. The caller may be
/// the web client, which names any path on this computer, so the answer
/// says only "couldn't read" or "isn't a certificate file": nothing of the
/// file's contents (a block's label, a private key in it). The details go
/// to the host's log.
pub fn check_settings_file(path: &str) -> Result<(), String> {
    let pem = read(path).map_err(|why| {
        log::warn!("Settings' company CA refused: {why}");
        format!("Nandi couldn't read the CA file {path}.")
    })?;
    company_ca::check_pem(&pem).map(drop).map_err(|why| {
        log::warn!("Settings' company CA refused: {path}: {why}");
        format!("The CA file {path} isn't a certificate file (PEM, certificates only).")
    })
}

type Stamp = (String, Option<SystemTime>);
type Loaded = Result<Arc<CompanyCa>, String>;
/// The proxy client built for one CA's bytes
type Built = Option<(Vec<u8>, reqwest::Client)>;

/// The last file loaded, until its path or modified time changes
static CACHE: Mutex<Option<(Stamp, Loaded)>> = Mutex::new(None);

/// The CA at `path`, from the cache while the file is unchanged
fn cached(path: &str) -> Loaded {
    let stamp = (
        path.to_string(),
        std::fs::metadata(path).and_then(|m| m.modified()).ok(),
    );
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((seen, result)) = cache.as_ref() {
        if *seen == stamp {
            return result.clone();
        }
    }
    let result = load(path).map(Arc::new);
    *cache = Some((stamp, result.clone()));
    result
}

/// The CA in effect for `registries`: only with a pip or npm registry, and
/// only when it passes the check. A file that fails is logged and left out,
/// so the proxy and containers stay as they were ([`describe`] tells Settings).
pub fn current(registries: &PackageRegistries) -> Option<Arc<CompanyCa>> {
    if registries.pip.is_none() && registries.npm.is_none() {
        return None;
    }
    let path = registries.ca_file.as_deref()?;
    match cached(path) {
        Ok(ca) => Some(ca),
        Err(why) => {
            log::warn!("Company CA not used: {why}");
            None
        }
    }
}

/// The CA as Settings shows it
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FoundCa {
    /// The file
    pub path: String,
    /// Where the path was read: `~/.npmrc`, or Settings
    pub source: String,
    /// Why it isn't used, when it isn't
    pub problem: Option<String>,
}

/// What Settings shows about the CA file in effect: Settings' own, else the
/// one this computer's config names
pub fn describe(found: &HostRegistries, over: &PackageRegistries) -> Option<FoundCa> {
    let (path, source) = match (&over.ca_file, &found.ca_file) {
        (Some(path), _) => (path.clone(), "Settings".to_string()),
        (None, Some(ca)) => (ca.value.clone(), ca.source.clone()),
        (None, None) => return None,
    };
    Some(FoundCa {
        problem: cached(&path).err(),
        path,
        source,
    })
}

/// What a container with the registry environment needs for the CA
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerCa {
    /// Nandi's copy of the checked file, to bind read-only at [`TARGET`]
    pub source: String,
    /// The variables that point tools at the joined bundle. Only for images
    /// whose entrypoint makes it (Nandi's own); `NODE_EXTRA_CA_CERTS` is in
    /// [`super::proxy_env`].
    pub bundle_env: Vec<String>,
}

/// The variables that point curl, Python, pip and git at the joined bundle
/// in a container whose home is `home`
pub fn bundle_env(home: &str) -> Vec<String> {
    let bundle = format!("{}/{BUNDLE_IN_HOME}", home.trim_end_matches('/'));
    [
        "SSL_CERT_FILE",
        "REQUESTS_CA_BUNDLE",
        "CURL_CA_BUNDLE",
        "PIP_CERT",
        "GIT_SSL_CAINFO",
    ]
    .into_iter()
    .map(|name| format!("{name}={bundle}"))
    .collect()
}

/// The CA for a container whose home is `home`, if one is in effect. Writes
/// Nandi's copy of the file (`~/.nandi/local/company-ca/`) when it changed.
pub fn for_container(registries: &PackageRegistries, home: &str) -> Option<ContainerCa> {
    let ca = current(registries)?;
    match write_copy(&ca) {
        Ok(path) => Some(ContainerCa {
            source: path.to_string_lossy().into_owned(),
            bundle_env: bundle_env(home),
        }),
        Err(why) => {
            log::warn!("Company CA not used in containers: {why}");
            None
        }
    }
}

/// Writes `ca`'s checked certificates to Nandi's own copy
/// (`~/.nandi/local/company-ca/`), see [`write_copy_in`]
fn write_copy(ca: &CompanyCa) -> Result<PathBuf, String> {
    let dir = crate::utils::nandi_config::local_dir()?.join("company-ca");
    write_copy_in(&dir, &ca.pem, &|old| std::fs::remove_file(old))
}

/// Writes `pem` to `dir/<sha256 prefix>.pem`, once: a copy is named by its
/// bytes and never replaced, because Windows refuses to replace a file a
/// running container has bind-mounted (and a failed replace would block
/// every new container). Written whole, then renamed into place, so a
/// container never mounts half a file. Older copies are removed with
/// `remove`, best effort: one still mounted stays until a later call.
fn write_copy_in(
    dir: &std::path::Path,
    pem: &[u8],
    remove: &dyn Fn(&std::path::Path) -> std::io::Result<()>,
) -> Result<PathBuf, String> {
    use sha2::Digest as _;

    // Containers start in parallel: one writer at a time
    static WRITING: Mutex<()> = Mutex::new(());
    let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let digest = sha2::Sha256::digest(pem);
    let name: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    let path = dir.join(format!("{name}.pem"));
    if !path.is_file() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("couldn't make {}: {e}", dir.display()))?;
        let temporary = dir.join(format!("{name}.pem.new"));
        std::fs::write(&temporary, pem)
            .and_then(|()| std::fs::rename(&temporary, &path))
            .map_err(|e| format!("couldn't write {}: {e}", path.display()))?;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for old in entries.flatten().map(|entry| entry.path()) {
            if old != path {
                // Still mounted by a running container: tried again later
                let _ = remove(&old);
            }
        }
    }
    Ok(path)
}

/// The proxy's client for a registry's upstream: `shared`, or one with the
/// company CA among its roots when a CA is in effect. Built again only when
/// the CA's bytes change.
pub fn client(shared: &reqwest::Client, registries: &PackageRegistries) -> reqwest::Client {
    static BUILT: LazyLock<Mutex<Built>> = LazyLock::new(|| Mutex::new(None));
    let Some(ca) = current(registries) else {
        return shared.clone();
    };
    let mut held = BUILT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((pem, client)) = held.as_ref() {
        if *pem == ca.pem {
            return client.clone();
        }
    }
    match build_client(&ca.pem) {
        Ok(client) => {
            *held = Some((ca.pem.clone(), client.clone()));
            client
        }
        Err(why) => {
            log::warn!("Company CA not trusted by the registry proxy: {why}");
            shared.clone()
        }
    }
}

/// [`super::http_proxy::client_builder`] trusting the certificates in `pem`
/// as well as the system's
fn build_client(pem: &[u8]) -> Result<reqwest::Client, String> {
    let mut builder = super::http_proxy::client_builder().timeout(super::registry_proxy::TIMEOUT);
    for certificate in reqwest::Certificate::from_pem_bundle(pem).map_err(|e| e.to_string())? {
        builder = builder.add_root_certificate(certificate);
    }
    builder.build().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::domain::settings::RegistryUpstream;

    fn certificate() -> String {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(vec!["ca.example.com".to_string()]).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.self_signed(&key).unwrap().pem()
    }

    fn with_registry(ca_file: Option<&std::path::Path>) -> PackageRegistries {
        PackageRegistries {
            npm: Some(RegistryUpstream {
                url: "https://registry.example.com/".into(),
                entry: String::new(),
            }),
            ca_file: ca_file.map(|p| p.to_string_lossy().into_owned()),
            ..Default::default()
        }
    }

    #[test]
    fn a_checked_file_is_used_only_with_a_registry() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ca-registry.pem");
        std::fs::write(&file, certificate()).unwrap();
        let ca = current(&with_registry(Some(&file))).unwrap();
        assert!(ca.pem.starts_with(b"-----BEGIN CERTIFICATE-----"));
        let no_registry = PackageRegistries {
            ca_file: Some(file.to_string_lossy().into_owned()),
            ..Default::default()
        };
        assert!(current(&no_registry).is_none());
        assert!(current(&with_registry(None)).is_none());
    }

    #[test]
    fn a_file_with_a_private_key_is_refused_and_explained() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ca-with-key.pem");
        let key = rcgen::KeyPair::generate().unwrap();
        std::fs::write(&file, format!("{}{}", certificate(), key.serialize_pem())).unwrap();
        let registries = with_registry(Some(&file));
        assert!(current(&registries).is_none());
        let why = cached(registries.ca_file.as_deref().unwrap()).unwrap_err();
        assert!(why.contains("private key"), "{why}");
        let shown = describe(&HostRegistries::default(), &registries).unwrap();
        assert_eq!(shown.source, "Settings");
        assert!(shown.problem.unwrap().contains("private key"));
    }

    #[test]
    fn a_missing_file_is_explained_and_a_changed_one_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ca-changing.pem");
        let registries = with_registry(Some(&file));
        assert!(cached(registries.ca_file.as_deref().unwrap())
            .unwrap_err()
            .contains("can't read"));
        std::fs::write(&file, certificate()).unwrap();
        assert!(cached(registries.ca_file.as_deref().unwrap()).is_ok());
        let first = current(&registries).unwrap().pem.clone();
        // A new file, a new modified time
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(&file, certificate()).unwrap();
        assert_ne!(current(&registries).unwrap().pem, first);
    }

    #[test]
    fn each_ca_gets_its_own_copy_and_old_ones_go_when_they_can() {
        let dir = tempfile::tempdir().unwrap();
        let remove = |old: &std::path::Path| std::fs::remove_file(old);
        let first = write_copy_in(dir.path(), b"first", &remove).unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), b"first");
        // The same CA: the same path, the file not written again
        assert_eq!(write_copy_in(dir.path(), b"first", &remove).unwrap(), first);

        // A new CA while the old copy is in use: a new path, and the failed
        // removal doesn't stop it
        let in_use = |_: &std::path::Path| Err(std::io::Error::other("in use"));
        let second = write_copy_in(dir.path(), b"second", &in_use).unwrap();
        assert_ne!(second, first);
        assert_eq!(std::fs::read(&second).unwrap(), b"second");
        assert!(first.is_file(), "kept while in use");

        // Later the old copy goes
        assert_eq!(
            write_copy_in(dir.path(), b"second", &remove).unwrap(),
            second
        );
        assert!(!first.exists());
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
    }

    #[test]
    fn a_folder_is_not_a_ca_file() {
        let dir = tempfile::tempdir().unwrap();
        let why = load(&dir.path().to_string_lossy()).unwrap_err();
        assert!(why.contains("isn't a file"), "{why}");
    }

    #[test]
    fn the_bundle_variables_point_into_the_home() {
        let env = bundle_env("/home/agent/");
        for name in [
            "SSL_CERT_FILE",
            "REQUESTS_CA_BUNDLE",
            "CURL_CA_BUNDLE",
            "PIP_CERT",
        ] {
            assert!(
                env.contains(&format!("{name}=/home/agent/.nandi/ca-bundle.pem")),
                "{name}: {env:?}"
            );
        }
        // Node adds to its own roots: it reads the mounted file, not the bundle
        assert!(env.iter().all(|v| !v.starts_with("NODE_EXTRA_CA_CERTS")));
        // Nandi sets them, so an agent can't (`agent::TLS_ENV`)
        for pair in env.iter().chain(&[format!("NODE_EXTRA_CA_CERTS={TARGET}")]) {
            let (name, value) = pair.split_once('=').unwrap();
            let mine = std::collections::BTreeMap::from([(name.to_string(), value.to_string())]);
            assert!(
                crate::services::domain::agent::container_env(mine).is_err(),
                "{name}"
            );
        }
    }

    #[test]
    fn every_image_carries_the_same_join_script() {
        let runtime = include_str!("../../../../runtimes/nandi-runtime/company-ca.sh");
        let connectors = include_str!("../../../../runtimes/nandi-connectors/company-ca.sh");
        let harness = include_str!("../../../../runtimes/nandi-harness/company-ca.sh");
        assert_eq!(runtime, connectors);
        assert_eq!(runtime, harness);
        // The paths the app uses are the ones the script reads and writes
        assert!(runtime.contains(&format!("CA={TARGET}")));
        assert!(runtime.contains(&format!("$HOME/{BUNDLE_IN_HOME}")));
        let dockerfiles = [
            include_str!("../../../../runtimes/nandi-runtime/Dockerfile"),
            include_str!("../../../../runtimes/nandi-connectors/Dockerfile"),
            include_str!("../../../../runtimes/nandi-harness/Dockerfile"),
        ];
        for dockerfile in dockerfiles {
            assert!(dockerfile.contains(JOIN_SCRIPT), "copied and made runnable");
        }
        // The harness entrypoint hands over to it, so Codex's setup still runs
        let entrypoint = include_str!("../../../../runtimes/nandi-harness/entrypoint.sh");
        assert!(entrypoint.contains(&format!("exec {JOIN_SCRIPT} \"$@\"")));
    }

    #[test]
    fn the_proxy_client_trusts_the_ca() {
        assert!(build_client(certificate().as_bytes()).is_ok());
    }
}
