//! The tracker list: sites that only track people, which the browser pilots
//! refuse without asking (`services::pilots::trackers`).
//!
//! A copy ships with the app (`resources/trackers/trackers.txt`, Peter
//! Lowe's list, used with permission), read as untrusted text: only lines
//! that are plain lowercase host names count, the rest are skipped. Newer
//! lists come signed from the registry (`services::pilots::tracker_updates`)
//! and are read strictly ([`TrackerList::from_signed`]): one bad name, no
//! names, or too many, and the whole list is refused.
//!
//! A listed domain covers itself and its subdomains, on label boundaries:
//! `doubleclick.net` covers `ad.doubleclick.net`, never `notdoubleclick.net`.
//! An IP address is never a tracker. The list only refuses: nothing here
//! can let an agent reach a site.

use std::collections::HashSet;
use std::fmt;
use std::sync::LazyLock;

use sha2::{Digest, Sha256};

/// The list shipped with the app
const SHIPPED: &str = include_str!("../../../resources/trackers/trackers.txt");

/// The shipped file's version line (`# Version: 2026.11.28`)
const VERSION_LINE: &str = "# Version:";

/// The most domains a signed list may hold (the source has about 3,500)
pub const MOST_DOMAINS: usize = 100_000;

static SHIPPED_LIST: LazyLock<TrackerList> = LazyLock::new(|| TrackerList::parse(SHIPPED));

/// A list's version: a date, `2026.11.28`, with an optional fourth number
/// for a second list on one day (`2026.11.28.1`). Compared number by number.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct TrackerVersion(Vec<u32>);

impl TrackerVersion {
    pub fn parse(text: &str) -> Result<Self, String> {
        let numbers: Option<Vec<u32>> = text
            .trim()
            .split('.')
            .map(|part| {
                let digits =
                    !part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit());
                digits.then(|| part.parse().ok()).flatten()
            })
            .collect();
        match numbers {
            Some(numbers) if (3..=4).contains(&numbers.len()) => Ok(Self(numbers)),
            _ => Err(format!(
                "'{}' isn't a list version like 2026.11.28",
                text.trim()
            )),
        }
    }
}

impl fmt::Display for TrackerVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<String> = self.0.iter().map(u32::to_string).collect();
        write!(f, "{}", parts.join("."))
    }
}

/// What a signature over a list names: the first 40 hex digits of the
/// SHA-256 of its domains, one per line, each line ending in `\n`. It goes
/// where a release's commit goes in the publisher's signed statement
/// (`nandi sign --kind trackers --id trackers --release <version> --commit
/// <digest>`).
pub fn digest(domains: &[String]) -> String {
    let mut hash = Sha256::new();
    for domain in domains {
        hash.update(domain.as_bytes());
        hash.update(b"\n");
    }
    let hex: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    hex[..40].to_string()
}

/// A set of tracker domains, with the version it came as
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackerList {
    version: TrackerVersion,
    domains: HashSet<String>,
}

impl TrackerList {
    /// The list shipped with the app, read once
    pub fn shipped() -> &'static TrackerList {
        &SHIPPED_LIST
    }

    /// Reads one domain per line. `#` lines, blank lines and anything that
    /// isn't a plain lowercase host name are skipped. A `# Version:` line
    /// names the version (none: the oldest).
    pub fn parse(text: &str) -> Self {
        let version = text
            .lines()
            .find_map(|line| line.trim().strip_prefix(VERSION_LINE))
            .and_then(|v| TrackerVersion::parse(v).ok())
            .unwrap_or_default();
        let domains = text
            .lines()
            .map(str::trim)
            .filter(|line| is_plain_host(line))
            .map(str::to_string)
            .collect();
        Self { version, domains }
    }

    /// A list from the registry, after its signature checked out. Strict:
    /// every entry must be a plain lowercase host name, with at least one
    /// and at most [`MOST_DOMAINS`].
    pub fn from_signed(version: &str, domains: &[String]) -> Result<Self, String> {
        let version = TrackerVersion::parse(version)?;
        if domains.is_empty() {
            return Err("The list has no domains".to_string());
        }
        if domains.len() > MOST_DOMAINS {
            return Err(format!(
                "The list has {} domains, more than {MOST_DOMAINS}",
                domains.len()
            ));
        }
        if let Some(bad) = domains.iter().find(|d| !is_plain_host(d)) {
            let shown: String = bad.chars().take(80).collect();
            return Err(format!("'{shown}' isn't a plain host name"));
        }
        Ok(Self {
            version,
            domains: domains.iter().cloned().collect(),
        })
    }

    pub fn version(&self) -> &TrackerVersion {
        &self.version
    }

    /// How many domains it lists
    pub fn size(&self) -> usize {
        self.domains.len()
    }

    /// The listed domain that covers `host` (the host itself or a parent
    /// domain), if any. Case and a trailing dot don't matter; an IP address
    /// never matches.
    pub fn matching(&self, host: &str) -> Option<&str> {
        let host = normalize(host)?;
        let mut rest = host.as_str();
        loop {
            if let Some(found) = self.domains.get(rest) {
                return Some(found.as_str());
            }
            // The next parent, on a label boundary
            rest = rest.split_once('.')?.1;
        }
    }

    /// Whether `host` or a parent domain of it is on the list
    pub fn is_tracker(&self, host: &str) -> bool {
        self.matching(host).is_some()
    }
}

/// `host` lowercased, without `[ ]` or a trailing dot. `None` for an IP
/// address or an empty name.
fn normalize(host: &str) -> Option<String> {
    let bare = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    if bare.is_empty() || bare.parse::<std::net::IpAddr>().is_ok() {
        return None;
    }
    Some(bare.to_ascii_lowercase())
}

/// A plain lowercase host name: two or more labels of `a-z`, `0-9` and
/// inner `-`, at most 253 characters, not ending in a numeric label
fn is_plain_host(line: &str) -> bool {
    if line.is_empty() || line.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = line.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        && !labels
            .last()
            .is_some_and(|tld| tld.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> TrackerList {
        TrackerList::parse("# a comment\n\ndoubleclick.net\ntrack.example.com\n")
    }

    #[test]
    fn a_listed_domain_covers_its_subdomains() {
        let list = list();
        assert!(list.is_tracker("doubleclick.net"));
        assert!(list.is_tracker("ad.doubleclick.net"));
        assert!(list.is_tracker("a.b.ad.doubleclick.net"));
        assert_eq!(list.matching("ad.doubleclick.net"), Some("doubleclick.net"));
        assert!(list.is_tracker("x.track.example.com"));
    }

    #[test]
    fn lookalikes_and_parents_of_a_listed_name_are_not_trackers() {
        let list = list();
        assert!(!list.is_tracker("notdoubleclick.net"));
        assert!(!list.is_tracker("doubleclick.net.example.org"));
        assert!(!list.is_tracker("doubleclick.com"));
        // A listed subdomain doesn't cover its parent or siblings
        assert!(!list.is_tracker("example.com"));
        assert!(!list.is_tracker("www.example.com"));
        assert!(!list.is_tracker("net"));
    }

    #[test]
    fn case_and_a_trailing_dot_do_not_matter() {
        let list = list();
        assert!(list.is_tracker("AD.DoubleClick.NET"));
        assert!(list.is_tracker("ad.doubleclick.net."));
        assert!(list.is_tracker(" doubleclick.net "));
    }

    #[test]
    fn ip_addresses_never_match() {
        let list = TrackerList::parse("doubleclick.net\n");
        assert!(!list.is_tracker("127.0.0.1"));
        assert!(!list.is_tracker("[::1]"));
        assert!(!list.is_tracker("::1"));
        assert!(!list.is_tracker(""));
        assert!(!list.is_tracker("."));
    }

    #[test]
    fn only_plain_lowercase_host_names_are_read() {
        let list = TrackerList::parse(
            "ok.example.com\n\
             Upper.Example.com\n\
             0.0.0.0 hosts-style.com\n\
             *.wild.com\n\
             ||adblock.com^\n\
             single\n\
             1.2.3.4\n\
             -dash.com\n\
             dash-.com\n\
             under_score.com\n\
             with space.com\n\
             spaced.example.org   \n",
        );
        assert!(list.is_tracker("ok.example.com"));
        assert!(list.is_tracker("spaced.example.org"));
        assert_eq!(list.size(), 2);
    }

    #[test]
    fn the_shipped_list_reads_and_holds_known_trackers() {
        let list = TrackerList::shipped();
        assert!(list.size() > 3000, "{} domains", list.size());
        assert!(list.is_tracker("ad.doubleclick.net"));
        assert!(!list.is_tracker("example.com"));
        // Every non-comment line of the file was read
        let lines = SHIPPED
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .count();
        assert_eq!(list.size(), lines);
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|d| d.to_string()).collect()
    }

    #[test]
    fn versions_compare_number_by_number() {
        let v = |t: &str| TrackerVersion::parse(t).unwrap();
        assert!(v("2026.11.28") < v("2026.11.29"));
        assert!(v("2026.11.28") < v("2026.11.28.1"));
        assert!(v("2026.12.1") > v("2026.11.30"));
        assert_eq!(v("2026.11.28").to_string(), "2026.11.28");
        for bad in [
            "",
            "2026",
            "2026.11",
            "2026.11.x",
            "1.2.3.4.5",
            "-1.2.3",
            "2026..28",
        ] {
            assert!(TrackerVersion::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_shipped_list_names_its_version() {
        let shipped = TrackerList::shipped().version();
        assert_eq!(shipped, &TrackerVersion::parse("2026.11.28").unwrap());
    }

    #[test]
    fn a_signed_list_is_read_strictly() {
        let list = TrackerList::from_signed("2026.12.1", &names(&["doubleclick.net"])).unwrap();
        assert!(list.is_tracker("ad.doubleclick.net"));
        assert_eq!(list.version().to_string(), "2026.12.1");
        assert!(TrackerList::from_signed("2026.12.1", &[]).is_err());
        assert!(TrackerList::from_signed("latest", &names(&["a.com"])).is_err());
        for bad in [
            "Upper.com",
            "*.wild.com",
            "1.2.3.4",
            "single",
            "a.com evil",
            "",
        ] {
            assert!(
                TrackerList::from_signed("2026.12.1", &names(&["ok.com", bad])).is_err(),
                "{bad}"
            );
        }
        let many: Vec<String> = (0..=MOST_DOMAINS).map(|i| format!("d{i}.com")).collect();
        assert!(TrackerList::from_signed("2026.12.1", &many).is_err());
    }

    #[test]
    fn the_digest_names_the_domains_in_order() {
        // The registry's tool computes the same: sha256("a.com\nb.com\n")[:40]
        let a = digest(&names(&["a.com", "b.com"]));
        assert_eq!(a, "18352c8245cbba65ec25cb456df9b53edec15d7d");
        assert_ne!(a, digest(&names(&["b.com", "a.com"])));
        assert_ne!(a, digest(&names(&["a.com", "b.co"])));
    }
}
