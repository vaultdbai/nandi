//! The tracker list: sites that only track people, which the browser pilots
//! refuse without asking (`services::pilots::trackers`).
//!
//! The list ships with the app (`resources/trackers/trackers.txt`, Peter
//! Lowe's list, used with permission). It is read as untrusted text: only
//! lines that are plain lowercase host names count, the rest are skipped.
//!
//! A listed domain covers itself and its subdomains, on label boundaries:
//! `doubleclick.net` covers `ad.doubleclick.net`, never `notdoubleclick.net`.
//! An IP address is never a tracker. The list only refuses: nothing here
//! can let an agent reach a site.

use std::collections::HashSet;
use std::sync::LazyLock;

/// The list shipped with the app
const SHIPPED: &str = include_str!("../../../resources/trackers/trackers.txt");

static SHIPPED_LIST: LazyLock<TrackerList> = LazyLock::new(|| TrackerList::parse(SHIPPED));

/// A set of tracker domains
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackerList {
    domains: HashSet<String>,
}

impl TrackerList {
    /// The list shipped with the app, read once
    pub fn shipped() -> &'static TrackerList {
        &SHIPPED_LIST
    }

    /// Reads one domain per line. `#` lines, blank lines and anything that
    /// isn't a plain lowercase host name are skipped.
    pub fn parse(text: &str) -> Self {
        let domains = text
            .lines()
            .map(str::trim)
            .filter(|line| is_plain_host(line))
            .map(str::to_string)
            .collect();
        Self { domains }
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
        assert_eq!(list.domains.len(), 2);
    }

    #[test]
    fn the_shipped_list_reads_and_holds_known_trackers() {
        let list = TrackerList::shipped();
        assert!(list.domains.len() > 3000, "{} domains", list.domains.len());
        assert!(list.is_tracker("ad.doubleclick.net"));
        assert!(!list.is_tracker("example.com"));
        // Every non-comment line of the file was read
        let lines = SHIPPED
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .count();
        assert_eq!(list.domains.len(), lines);
    }
}
