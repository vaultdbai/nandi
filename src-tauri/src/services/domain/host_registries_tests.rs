//! Tests for reading the host's npm, pip and uv config

use super::*;

const SECRET: &str = "SECRET-TOKEN-0123456789";

fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn no_env() -> HashMap<String, String> {
    HashMap::new()
}

// ---- npm ------------------------------------------------------------------

#[test]
fn npmrc_registry_token_and_comments() {
    let text = format!(
        "\u{feff}; a comment\r\n# another\r\nregistry=https://art.example.com/api/npm/npm/\r\n//art.example.com/api/npm/npm/:_authToken={SECRET} # trailing\r\nstrict-ssl=true\r\n"
    );
    let config = parse_npmrc(&text, "~/.npmrc", &no_env());
    assert_eq!(
        config.registry,
        Some(Sourced::new(
            "https://art.example.com/api/npm/npm/",
            "~/.npmrc"
        ))
    );
    let credential = config
        .credential_for("https://art.example.com/api/npm/npm/")
        .expect("the token is found for its registry");
    assert_eq!(credential.secret, HostSecret::Token(SECRET.to_string()));
    assert_eq!(credential.source, "~/.npmrc");
    assert!(config.warnings.is_empty(), "{:?}", config.warnings);
}

#[test]
fn npm_registry_urls_never_keep_a_login() {
    let text = format!(
        "registry=https://alice:{SECRET}@art.example.com/api/npm/npm/\n@acme:registry=https://{SECRET}@acme.example.com/npm/\n//acme.example.com/npm/:_authToken=from-the-dart\n"
    );
    let config = parse_npmrc(&text, "~/.npmrc", &no_env());
    let (default, scopes) = config.upstreams();
    let default = default.unwrap();
    assert_eq!(default.url, "https://art.example.com/api/npm/npm/");
    assert_eq!(
        default.credential.unwrap().secret,
        HostSecret::Basic {
            user: "alice".into(),
            password: SECRET.into()
        }
    );
    let acme = &scopes["@acme"];
    assert_eq!(acme.url, "https://acme.example.com/npm/");
    // The nerf dart's login wins over one in the URL
    assert_eq!(
        acme.credential.as_ref().unwrap().secret,
        HostSecret::Token("from-the-dart".into())
    );

    let from_env = NpmHostConfig::from_env(&env(&[(
        "NPM_CONFIG_REGISTRY",
        &format!("https://u:{SECRET}@env.example.com/"),
    )]));
    let (default, _) = from_env.upstreams();
    let default = default.unwrap();
    assert_eq!(default.url, "https://env.example.com/");
    assert!(default.credential.is_some());
    assert!(!format!("{from_env:?}{config:?}").contains(SECRET));
}

#[test]
fn npmrc_auth_forms() {
    let encoded = STANDARD.encode("alice:s3cret");
    let password = STANDARD.encode("p@ss");
    let text = format!(
        "//a.example.com/:_auth={encoded}\n//b.example.com/:username=bob\n//b.example.com/:_password={password}\n//c.example.com/:_authToken=\"quoted\"\n//c.example.com/:always-auth=true\n"
    );
    let config = parse_npmrc(&text, "f", &no_env());
    assert_eq!(
        config.credentials["//a.example.com/"].secret,
        HostSecret::Basic {
            user: "alice".into(),
            password: "s3cret".into()
        }
    );
    assert_eq!(
        config.credentials["//b.example.com/"].secret,
        HostSecret::Basic {
            user: "bob".into(),
            password: "p@ss".into()
        }
    );
    let c = &config.credentials["//c.example.com/"];
    assert_eq!(c.secret, HostSecret::Token("quoted".into()));
    assert!(c.always_auth);
}

#[test]
fn npmrc_expands_variables_from_the_given_env_only() {
    let text = "registry=https://${HOST}/npm/\n//${HOST}/npm/:_authToken=${NPM_TOKEN}\n";
    let config = parse_npmrc(
        text,
        "f",
        &env(&[("HOST", "art.example.com"), ("NPM_TOKEN", SECRET)]),
    );
    assert_eq!(
        config.registry.as_ref().unwrap().value,
        "https://art.example.com/npm/"
    );
    assert!(config
        .credential_for("https://art.example.com/npm/")
        .is_some());

    // A variable that is not set drops the setting and names only the variable
    let config = parse_npmrc("//a.example.com/:_authToken=${MISSING}\n", "f", &no_env());
    assert!(config.credentials.is_empty());
    assert_eq!(config.warnings.len(), 1);
    assert!(
        config.warnings[0].contains("MISSING"),
        "{:?}",
        config.warnings
    );
}

#[test]
fn npmrc_scopes_and_public_defaults() {
    let text = "@acme:registry=https://acme.example.com/npm/\nregistry=https://registry.npmjs.org/\n@pub:registry=https://registry.npmjs.org/\n";
    let config = parse_npmrc(text, "f", &no_env());
    assert_eq!(config.scopes.len(), 1);
    assert_eq!(
        config.scopes["@acme"].value,
        "https://acme.example.com/npm/"
    );
    assert_eq!(
        config.registry, None,
        "the public registry is no company registry"
    );
}

#[test]
fn npmrc_strict_ssl_false_is_ignored_with_a_warning() {
    let config = parse_npmrc("strict-ssl=false\n_authToken=abc\n", "f", &no_env());
    assert_eq!(config.warnings.len(), 2);
    assert!(config.warnings.iter().all(|w| !w.contains("abc")));
}

#[test]
fn a_credential_is_found_from_a_folder_above_the_registry() {
    let text = format!("//art.example.com/:_authToken={SECRET}\n");
    let config = parse_npmrc(&text, "f", &no_env());
    assert!(config
        .credential_for("https://art.example.com/api/npm/npm/")
        .is_some());
    assert!(config
        .credential_for("https://other.example.com/api/npm/npm/")
        .is_none());
}

#[test]
fn npm_env_beats_the_user_file_beats_the_global_file() {
    let from_env =
        NpmHostConfig::from_env(&env(&[("npm_config_registry", "https://env.example.com/")]));
    let user = parse_npmrc(
        "registry=https://user.example.com/\n@s:registry=https://s.example.com/\n",
        "user",
        &no_env(),
    );
    let global = parse_npmrc(
        &format!("registry=https://global.example.com/\n//global.example.com/:_authToken={SECRET}\n@s:registry=https://other.example.com/\n"),
        "global",
        &no_env(),
    );
    let merged = from_env.clone().over(user.clone()).over(global.clone());
    assert_eq!(merged.registry.unwrap().value, "https://env.example.com/");

    let merged = NpmHostConfig::default()
        .over(user.clone())
        .over(global.clone());
    assert_eq!(
        merged.registry.as_ref().unwrap().value,
        "https://user.example.com/"
    );
    assert_eq!(
        merged.scopes["@s"].value, "https://s.example.com/",
        "the user file wins"
    );

    let only_global = NpmHostConfig::default().over(global);
    assert!(only_global.upstreams().0.unwrap().credential.is_some());
}

#[test]
fn a_secret_never_prints() {
    let credential = HostCredential {
        secret: HostSecret::Basic {
            user: "alice".into(),
            password: SECRET.into(),
        },
        source: "~/.npmrc".into(),
        always_auth: false,
    };
    let shown = format!("{credential:?}");
    assert!(
        !shown.contains(SECRET) && !shown.contains("alice"),
        "{shown}"
    );
    let config = parse_npmrc(
        &format!("//a.example.com/:_authToken={SECRET}\n"),
        "f",
        &no_env(),
    );
    assert!(!format!("{config:?}").contains(SECRET));
}

#[test]
fn wire_forms_cover_every_way_the_secret_travels() {
    let (header, secrets) = HostSecret::Token("tok".into()).wire();
    assert_eq!(header, "Bearer tok");
    assert_eq!(secrets, ["tok"]);
    let (header, secrets) = HostSecret::Basic {
        user: "u".into(),
        password: "p".into(),
    }
    .wire();
    assert_eq!(header, format!("Basic {}", STANDARD.encode("u:p")));
    assert!(secrets.contains(&"p".to_string()));
    assert!(secrets.contains(&"u:p".to_string()));
    assert!(secrets.contains(&STANDARD.encode("u:p")));
}

// ---- pip and uv -----------------------------------------------------------

#[test]
fn pip_conf_install_beats_global_and_user_info_is_split_out() {
    let text = format!(
        "[global]\nindex-url = https://global.example.com/simple\ntrusted-host = global.example.com\n\n[install]\nindex-url = https://user:{SECRET}@art.example.com/api/pypi/pypi/simple\nextra-index-url =\n  https://one.example.com/simple\n  https://two.example.com/simple\ncert = /etc/ca.pem\n"
    );
    let config = parse_pip_conf(&text, "pip.conf");
    let index = config.index_url.expect("an index");
    assert_eq!(index.url, "https://art.example.com/api/pypi/pypi/simple");
    assert!(!index.url.contains(SECRET) && !index.url.contains('@'));
    assert_eq!(
        index.credential.unwrap().secret,
        HostSecret::Basic {
            user: "user".into(),
            password: SECRET.into()
        }
    );
    assert_eq!(config.extra_index_urls.len(), 2);
    assert_eq!(config.cert.unwrap().value, "/etc/ca.pem");
    assert!(config.warnings.iter().any(|w| w.contains("trusted-host")));
    assert!(config.warnings.iter().all(|w| !w.contains(SECRET)));
}

#[test]
fn pip_env_beats_files_and_percent_encoding_is_decoded() {
    let from_env = PipHostConfig::from_env(&env(&[(
        "PIP_INDEX_URL",
        "https://me%40corp:p%2Fw@env.example.com/simple",
    )]));
    let file = parse_pip_conf("[global]\nindex-url=https://file.example.com/simple\n", "f");
    let merged = from_env.over(file);
    let index = merged.index_url.unwrap();
    assert_eq!(index.url, "https://env.example.com/simple");
    assert_eq!(
        index.credential.unwrap().secret,
        HostSecret::Basic {
            user: "me@corp".into(),
            password: "p/w".into()
        }
    );
}

#[test]
fn pip_public_default_and_nandi_virtual_host_are_not_company_registries() {
    for url in [
        "https://pypi.org/simple",
        "https://files.pythonhosted.org/x",
        "http://pip.nandi.internal/simple/",
    ] {
        let config = parse_pip_conf(&format!("[global]\nindex-url={url}\n"), "f");
        assert!(config.index_url.is_none(), "{url}");
    }
}

#[test]
fn uv_toml_default_index_forms() {
    let array = "[[index]]\nname=\"a\"\nurl=\"https://a.example.com/simple\"\n\n[[index]]\nname=\"b\"\nurl=\"https://b.example.com/simple\"\ndefault=true\n";
    assert_eq!(
        parse_uv_toml(array, "uv.toml").unwrap().url,
        "https://b.example.com/simple"
    );
    assert_eq!(
        parse_uv_toml("index-url = \"https://c.example.com/simple\"\n", "uv.toml")
            .unwrap()
            .url,
        "https://c.example.com/simple"
    );
    assert_eq!(
        parse_uv_toml(
            "[pip]\nindex-url = \"https://d.example.com/simple\"\n",
            "uv.toml"
        )
        .unwrap()
        .url,
        "https://d.example.com/simple"
    );
    assert!(parse_uv_toml(
        "[[index]]\nurl=\"https://a.example.com/simple\"\n",
        "uv.toml"
    )
    .is_none());
    assert!(parse_uv_toml("not = [toml", "uv.toml").is_none());
}

#[test]
fn netrc_matches_the_machine_then_default() {
    let text = "machine other.example.com login x password y\nmachine art.example.com\n  login alice\n  password s3cret\ndefault login anon password anon\n";
    let found = netrc_login(text, "art.example.com", "~/.netrc").unwrap();
    assert_eq!(
        found.secret,
        HostSecret::Basic {
            user: "alice".into(),
            password: "s3cret".into()
        }
    );
    let fallback = netrc_login(text, "nope.example.com", "~/.netrc").unwrap();
    assert_eq!(
        fallback.secret,
        HostSecret::Basic {
            user: "anon".into(),
            password: "anon".into()
        }
    );
    assert!(netrc_login("machine a login b password c", "z", "n").is_none());
}

// ---- effective ------------------------------------------------------------

fn host() -> HostRegistries {
    HostRegistries {
        npm: Some(HostUpstream {
            url: "https://npm.host.example.com/".into(),
            credential: None,
            source: "~/.npmrc".into(),
        }),
        npm_scopes: BTreeMap::from([(
            "@acme".to_string(),
            HostUpstream {
                url: "https://acme.example.com/".into(),
                credential: None,
                source: "~/.npmrc".into(),
            },
        )]),
        pip: Some(HostUpstream {
            url: "https://pip.host.example.com/simple".into(),
            credential: None,
            source: "pip.conf".into(),
        }),
        ca_file: None,
        notes: Vec::new(),
    }
}

#[test]
fn the_override_wins_and_the_host_fills_the_rest() {
    let over = PackageRegistries {
        docker: Some("reg.example.com".into()),
        pip: Some(RegistryUpstream {
            url: "https://set.example.com/simple".into(),
            entry: "my-entry".into(),
        }),
        npm: None,
        ..Default::default()
    };
    let effective = host().effective(&over);
    assert_eq!(effective.docker.as_deref(), Some("reg.example.com"));
    assert_eq!(effective.pip.unwrap().entry, "my-entry");
    let npm = effective.npm.unwrap();
    assert_eq!(npm.url, "https://npm.host.example.com/");
    assert!(
        npm.entry.is_empty(),
        "a host upstream names no Lock box entry"
    );
    assert!(npm.found_on_host());

    assert_eq!(
        HostRegistries::default().effective(&PackageRegistries::default()),
        PackageRegistries::default()
    );
}

#[test]
fn expand_env_handles_edges() {
    let e = env(&[("A", "1")]);
    assert_eq!(expand_env("x${A}y${A}", &e).unwrap(), "x1y1");
    assert_eq!(expand_env("${a}", &e).unwrap(), "1", "any case");
    assert_eq!(expand_env("${B}", &e), Err("B".to_string()));
    assert_eq!(expand_env("no vars $ {", &e).unwrap(), "no vars $ {");
    assert_eq!(expand_env("open ${A", &e).unwrap(), "open ${A");
}

#[test]
fn a_ca_file_from_settings_wins_over_the_hosts() {
    let mut found = host();
    found.ca_file = Some(Sourced {
        value: "/etc/ssl/company.pem".into(),
        source: "~/.npmrc".into(),
    });
    let none = PackageRegistries::default();
    assert_eq!(
        found.effective(&none).ca_file.as_deref(),
        Some("/etc/ssl/company.pem")
    );
    let over = PackageRegistries {
        ca_file: Some("/home/me/other.pem".into()),
        ..Default::default()
    };
    assert_eq!(
        found.effective(&over).ca_file.as_deref(),
        Some("/home/me/other.pem")
    );
    assert_eq!(host().effective(&none).ca_file, None);
}
