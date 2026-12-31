//! The one definition of a site pattern, used wherever a site is
//! authorised: an agent's Internet access (`network.allow`), a Lock box
//! key's sites, a login's site, always-allowed sign-ins and the browser
//! pilot's sites.
//!
//! ```text
//! api.github.com   that name only
//! *.example.com    example.com itself and any number of names in front of it
//!                  (a.example.com, a.b.c.example.com), never evilexample.com
//! *                any host (network.allow only)
//! ```
//!
//! Ports (`network.allow` only): a rule with no port covers any port on the
//! hosts it names; a rule with a port covers only that port. A bare `*`
//! covers only the default port unless it names one. A wildcard never
//! reaches an internal address: that takes a rule naming the address itself
//! ([`names_exactly`]), and `address::reachable` refuses the rest.
//!
//! People may paste a whole address; [`host_and_port`] reduces it.

use super::net_guard;

/// `host:port` → (`host`, `Some("port")`). IPv6 literals aren't supported.
pub fn split_port(host: &str) -> (&str, Option<&str>) {
    match host.rsplit_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    }
}

/// What a person typed or pasted, reduced to `host` or `host:port`: the
/// scheme, user info, path, query and fragment of a pasted address are
/// dropped. Anything else comes back trimmed and unchanged, for the caller's
/// own checks to accept or refuse.
pub fn host_and_port(raw: &str) -> &str {
    let text = raw.trim();
    let (has_scheme, rest) = match text.split_once("://") {
        Some((scheme, rest))
            if !scheme.is_empty()
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) =>
        {
            (true, rest)
        }
        _ => (false, text),
    };
    let authority = match rest.find(['/', '?', '#']) {
        Some(end) => &rest[..end],
        None => rest,
    };
    // `user:pw@host`: only a pasted address carries one; a bare `user@host`
    // stays as typed, and is refused by the caller
    if has_scheme {
        authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host)
    } else {
        authority
    }
}

/// `host` without a `:port` (digits only) at its end
pub fn without_port(host: &str) -> &str {
    match split_port(host) {
        (name, Some(port))
            if !name.contains(':')
                && !name.starts_with('[')
                && !port.is_empty()
                && port.chars().all(|c| c.is_ascii_digit()) =>
        {
            name
        }
        _ => host,
    }
}

/// Whether `pattern` (lowercase, no port) covers `host` (lowercase, as a URL
/// carries it, no trailing dot). `*.base` covers `base` and every name under
/// it, whole labels only.
pub fn covers(pattern: &str, host: &str) -> bool {
    if pattern == "*" || pattern == host {
        return true;
    }
    let Some(base) = pattern.strip_prefix("*.") else {
        return false;
    };
    host == base
        || host
            .strip_suffix(base)
            .and_then(|front| front.strip_suffix('.'))
            .is_some_and(|front| front.split('.').all(|label| !label.is_empty()))
}

/// Whether a `network.allow` rule (`host`, `*.host` or `*`, with an optional
/// `:port`) covers a request to `host` on `port` (`None`: the scheme's
/// default port)
pub fn rule_covers(rule: &str, host: &str, port: Option<u16>) -> bool {
    let (pattern, rule_port) = split_port(rule);
    port_covers(pattern, rule_port, port) && covers(pattern, host)
}

/// Whether a rule for `pattern` with `rule_port` covers `port`
fn port_covers(pattern: &str, rule_port: Option<&str>, port: Option<u16>) -> bool {
    match rule_port {
        // Bare `*` stays on the default port; a named host takes any port
        None => pattern != "*" || port.is_none(),
        Some(p) => p.parse::<u16>().ok().is_some_and(|p| Some(p) == port),
    }
}

/// Whether a rule names `literal` (an IP address as text) itself, on exactly
/// `port`. No wildcard and no port left out: the only way an internal
/// address is reached.
pub fn names_exactly(rule: &str, literal: &str, port: Option<u16>) -> bool {
    let (name, rule_port) = split_port(rule);
    // `host.docker.internal` and `localhost` are this computer's names for
    // its loopback address (`address::resolve` dials it)
    let name = if literal == THIS_COMPUTER && is_this_computer_name(name) {
        THIS_COMPUTER
    } else {
        name
    };
    name == literal && rule_port.and_then(|p| p.parse().ok()) == port
}

/// The one address an agent's rule uses for a port on this computer
pub const THIS_COMPUTER: &str = "127.0.0.1";

/// A name that means this computer from an agent's container: `localhost`,
/// the loopback addresses, or Docker's `host.docker.internal`. A name only
/// (any `:port` already split off).
pub fn is_this_computer_name(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    matches!(
        bare,
        "localhost" | "host.docker.internal" | "::1" | THIS_COMPUTER
    )
}

/// What a person typed to allow one port on this computer (`3000`,
/// `localhost:3000`, `127.0.0.1:3000`, a pasted address) as the rule it adds
/// to `network.allow` (`127.0.0.1:3000`). A port is always needed, one at a
/// time, and never one an agent mustn't reach
/// ([`net_guard::refused_local_port`]); the error says why in plain words.
/// `nandi` is Nandi's own ports at runtime.
pub fn local_port_entry(input: &str, nandi: &[u16]) -> Result<String, String> {
    let text = host_and_port(input).to_ascii_lowercase();
    let (name, port) = if text.chars().all(|c| c.is_ascii_digit()) && !text.is_empty() {
        (THIS_COMPUTER, Some(text.as_str()))
    } else {
        split_port(&text)
    };
    if !is_this_computer_name(name) {
        return Err(
            "Only this computer can be named here: use a port number like 3000".to_string(),
        );
    }
    let Some(port) = port.filter(|p| !p.is_empty()) else {
        return Err(
            "Name one port, like 3000. Allowing this computer without a port isn't offered"
                .to_string(),
        );
    };
    let Ok(number) = port.parse::<u16>() else {
        return Err(if port.chars().all(|c| c.is_ascii_digit()) {
            "That port number is too big. Ports go up to 65535".to_string()
        } else {
            "One port at a time, like 3000: no ranges, lists or *".to_string()
        });
    };
    match net_guard::refused_local_port(number, nandi) {
        Some(reason) => Err(format!("Not allowed: {reason}")),
        None => Ok(format!("{THIS_COMPUTER}:{number}")),
    }
}

/// Whether `outer` (a rule's host, as above) covers everything `inner` (also
/// a rule's host) does. For the policy ceiling.
pub fn rule_contains(outer: &str, inner: &str) -> bool {
    let (outer_name, outer_port) = split_port(outer);
    let (inner_name, inner_port) = split_port(inner);
    let ports = match outer_port {
        None if outer_name != "*" => true,
        _ => outer_port == inner_port,
    };
    let names = outer_name == "*"
        || outer_name == inner_name
        || outer_name.strip_prefix("*.").is_some_and(|base| {
            let inner_base = inner_name.strip_prefix("*.").unwrap_or(inner_name);
            inner_base == base || inner_base.ends_with(&format!(".{base}"))
        });
    ports && names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wildcard_covers_the_name_and_any_depth_of_labels() {
        for (pattern, host, expect) in [
            ("*.google.com", "google.com", true),
            ("*.google.com", "a.google.com", true),
            ("*.google.com", "a.b.c.google.com", true),
            ("*.google.com", "evilgoogle.com", false),
            ("*.google.com", "google.com.evil.com", false),
            ("*.google.com", "xgoogle.com", false),
            ("*.google.com", ".google.com", false),
            ("*.google.com", "a..google.com", false),
            ("google.com", "google.com", true),
            ("google.com", "a.google.com", false),
            ("*", "anything.example", true),
        ] {
            assert_eq!(covers(pattern, host), expect, "{pattern} vs {host}");
        }
    }

    #[test]
    fn ports_follow_the_rule() {
        for (rule, host, port, expect) in [
            // No port: any port on the hosts it names
            ("*.corp.example.com", "x.corp.example.com", Some(8443), true),
            ("*.corp.example.com", "x.corp.example.com", None, true),
            ("api.github.com", "api.github.com", Some(8443), true),
            // A port: only that port
            ("api.github.com:8443", "api.github.com", Some(8443), true),
            ("api.github.com:8443", "api.github.com", Some(9000), false),
            ("api.github.com:8443", "api.github.com", None, false),
            // Bare `*`: the default port only, unless it names one
            ("*", "example.com", None, true),
            ("*", "example.com", Some(8443), false),
            ("*:8443", "example.com", Some(8443), true),
            ("*:8443", "example.com", None, false),
        ] {
            assert_eq!(
                rule_covers(rule, host, port),
                expect,
                "{rule} vs {host}:{port:?}"
            );
        }
    }

    #[test]
    fn an_address_is_named_with_its_exact_port_only() {
        assert!(names_exactly("127.0.0.1:8080", "127.0.0.1", Some(8080)));
        assert!(names_exactly("127.0.0.1", "127.0.0.1", None));
        assert!(!names_exactly("127.0.0.1", "127.0.0.1", Some(8080)));
        assert!(!names_exactly("127.0.0.1:8080", "127.0.0.1", None));
        assert!(!names_exactly("*", "127.0.0.1", None));
        assert!(!names_exactly("*.0.0.1", "127.0.0.1", None));
    }

    #[test]
    fn a_pasted_address_is_reduced_to_its_host() {
        for (raw, expect) in [
            (
                "https://foo.google.com:8443/path?q=1",
                "foo.google.com:8443",
            ),
            ("HTTP://user:pw@Foo.google.com/x#y", "Foo.google.com"),
            ("https://*.google.com/", "*.google.com"),
            (" *.google.com ", "*.google.com"),
            ("foo.google.com/path", "foo.google.com"),
            ("foo.google.com:8443", "foo.google.com:8443"),
            ("user@foo.google.com", "user@foo.google.com"),
        ] {
            assert_eq!(host_and_port(raw), expect, "{raw}");
        }
        assert_eq!(without_port("foo.google.com:8443"), "foo.google.com");
        assert_eq!(without_port("foo.google.com"), "foo.google.com");
        assert_eq!(without_port("[::1]"), "[::1]");
        assert_eq!(without_port("a:b"), "a:b");
    }

    #[test]
    fn a_rule_contains_what_it_covers() {
        assert!(rule_contains("*.x.com", "*.a.x.com"));
        assert!(rule_contains("*.x.com", "x.com"));
        assert!(rule_contains("*.x.com", "a.x.com:8443"));
        assert!(!rule_contains("*.x.com:8443", "a.x.com"));
        assert!(!rule_contains("*.a.x.com", "*.x.com"));
        assert!(!rule_contains("*.x.com", "evilx.com"));
        assert!(rule_contains("*", "a.x.com"));
        assert!(!rule_contains("*", "a.x.com:8443"));
        assert!(rule_contains("a.com", "a.com:8443"));
    }

    #[test]
    fn one_port_on_this_computer_becomes_one_rule() {
        let nandi = [17463, 11435];
        for (typed, rule) in [
            ("3000", "127.0.0.1:3000"),
            (" 127.0.0.1:3000 ", "127.0.0.1:3000"),
            ("localhost:8080", "127.0.0.1:8080"),
            ("http://localhost:5173/app?x=1", "127.0.0.1:5173"),
            ("host.docker.internal:9000", "127.0.0.1:9000"),
        ] {
            assert_eq!(
                local_port_entry(typed, &nandi).as_deref(),
                Ok(rule),
                "{typed}"
            );
        }
        for (typed, says) in [
            ("", "Only this computer"),
            ("127.0.0.1", "one port"),
            ("localhost", "one port"),
            ("localhost:*", "One port at a time"),
            ("127.0.0.1:3000-3010", "One port at a time"),
            ("127.0.0.1:3000,3001", "One port at a time"),
            ("127.0.0.1:99999", "too big"),
            ("0", "isn't a port"),
            ("example.com:3000", "Only this computer"),
            ("*:3000", "Only this computer"),
            ("17463", "Nandi's own"),
            ("127.0.0.1:11435", "Nandi's own"),
            ("2375", "Docker"),
            ("localhost:2376", "Docker"),
        ] {
            let error = local_port_entry(typed, &nandi).unwrap_err();
            assert!(error.contains(says), "{typed}: {error}");
        }
        // The ports Nandi runs on now, whatever they are
        assert!(local_port_entry("4321", &[4321]).is_err());
    }
}
