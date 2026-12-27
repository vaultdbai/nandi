fn main() {
    watch_build_env();

    // Windows: embed the common-controls v6 manifest via the linker for
    // *every* target, not just the app binary. tauri-build's default only
    // covers the bin, so test binaries load comctl32 v5 and crash at startup
    // with STATUS_ENTRYPOINT_NOT_FOUND (TaskDialogIndirect is v6-only).
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let embed_manifest = target_os == "windows" && target_env == "msvc";

    let mut attributes = tauri_build::Attributes::new();
    if embed_manifest {
        let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("windows-app-manifest.xml");
        println!("cargo:rerun-if-changed={}", manifest.display());
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
        attributes = attributes
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest());
    }
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}

/// The values read with `option_env!`: the sign-in client IDs
/// (`services::email::provider`, `services::auth::github`), a company's own
/// relay (`relay-defaults.md`), the pinned Ed25519 org policy public key
/// (`services::managed_policy`), and the addresses that turn on the free
/// trial and the public relay (`utils::env::feature_url`). Never a secret
/// the app must not carry, such as `NANDI_RELAY_SECRET`.
const BUILD_ENV: [&str; 9] = [
    "NANDI_MICROSOFT_CLIENT_ID",
    "NANDI_GOOGLE_CLIENT_ID",
    "NANDI_GOOGLE_CLIENT_SECRET",
    "NANDI_GITHUB_CLIENT_ID",
    "NANDI_DEFAULT_RELAY_URL",
    "NANDI_RELAY_JOIN_CODE",
    "NANDI_ORG_POLICY_PUBKEY",
    "NANDI_TRIAL_GATEWAY_URL",
    "NANDI_PUBLIC_RELAY_URL",
];

/// Rebuilds when a value in [`BUILD_ENV`] changes, and reads the ones not
/// set in the environment from `.env.local` at the repo root (ignored by
/// git), so a company build keeps its IDs in one file
/// (`docs/developer/company-build.md`)
fn watch_build_env() {
    for name in BUILD_ENV {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if let Some(key) = std::env::var("NANDI_ORG_POLICY_PUBKEY")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
    {
        check_policy_key(&key);
    }
    let file = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("..")
        .join(".env.local");
    // Watching a missing file would rebuild every time, so a new
    // `.env.local` is picked up by `cargo clean -p nandi` (company-build.md)
    let Ok(text) = std::fs::read_to_string(&file) else {
        return;
    };
    println!("cargo:rerun-if-changed={}", file.display());
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((name, raw_value)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let value = parse_env_value(raw_value);
        if !BUILD_ENV.contains(&name) {
            if name.starts_with("NANDI_") {
                println!("cargo:warning=.env.local: {name} isn't a build setting, so it's ignored");
            }
            continue;
        }
        if !value.is_empty() && std::env::var_os(name).is_none() {
            if name == "NANDI_ORG_POLICY_PUBKEY" {
                check_policy_key(value);
            }
            println!("cargo:rustc-env={name}={value}");
        }
    }
}

/// Fails the build when the pinned org policy key isn't `ed25519:` and
/// the base64 of 32 bytes: a malformed key would only show up later as
/// "signature failed" on every computer
fn check_policy_key(value: &str) {
    let ok = value.strip_prefix("ed25519:").is_some_and(|b64| {
        b64.len() == 44
            && b64.ends_with('=')
            && !b64.ends_with("==")
            && b64[..43]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    });
    if !ok {
        panic!(
            "NANDI_ORG_POLICY_PUBKEY must be the `ed25519:...` public key `nandi keygen` printed, got '{value}'"
        );
    }
}

/// Parses a `.env.local` value: strips matching double or single quotes, and
/// strips unquoted inline `#` comments.
fn parse_env_value(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(quote) = ['"', '\''].into_iter().find(|q| trimmed.starts_with(*q)) {
        if let Some(end) = trimmed[1..].find(quote) {
            return &trimmed[1..1 + end];
        }
    }
    trimmed
        .split_once(" #")
        .or_else(|| trimmed.split_once("\t#"))
        .map_or(trimmed, |(before, _)| before)
        .trim()
}
