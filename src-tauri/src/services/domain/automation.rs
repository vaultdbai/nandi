//! The user's standing hand-offs: "work like <work> goes to <agent>". Kept
//! in `settings.yaml` (`delegation.automations`), so they travel with the
//! gold copy. Only the person adds or removes one (Settings, or "Always
//! hand work like this" on a to-do); no tool the model can call writes
//! them. Nandi's prompt lists them, and the model decides whether an item
//! matches: there is no matcher here.
//!
//! ```yaml
//! delegation:
//!   automations:
//!     - id: a1b2c3d4
//!       work: Invoices from suppliers that need paying
//!       agent: bookkeeper
//! ```

use serde::{Deserialize, Serialize};
use specta::Type;

use super::{AgentId, DomainError, DomainResult};

/// The most rules one person keeps
pub const MAX_AUTOMATIONS: usize = 20;
/// Longest `work`, in characters
pub const MAX_WORK_CHARS: usize = 200;

/// One rule: work like `work` goes to the agent `agent`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct Automation {
    /// Short and stable: what a hand-off names in `automation`
    pub id: String,
    /// The kind of work, in the person's words
    pub work: String,
    /// The agent's ID
    pub agent: String,
}

impl Automation {
    /// A rule from the person's words, checked. `id` comes from the caller
    /// (the domain makes no random IDs).
    pub fn new(id: &str, work: &str, agent: &str) -> DomainResult<Self> {
        let rule = Self {
            id: id.trim().to_string(),
            work: work.split_whitespace().collect::<Vec<_>>().join(" "),
            agent: agent.trim().to_string(),
        };
        rule.check()?;
        Ok(rule)
    }

    pub(super) fn check(&self) -> DomainResult<()> {
        let invalid =
            |reason: String| DomainError::invalid("settings", "delegation.automations", reason);
        let id_ok = (1..=40).contains(&self.id.len())
            && self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !id_ok {
            return Err(invalid(format!("'{}' is not an automation ID", self.id)));
        }
        let work = self.work.trim();
        if work.is_empty() || work != self.work || work.contains('\n') {
            return Err(invalid("say what work it is in one line".to_string()));
        }
        if work.chars().count() > MAX_WORK_CHARS {
            return Err(invalid(format!(
                "the work is longer than {MAX_WORK_CHARS} characters"
            )));
        }
        AgentId::parse(self.agent.as_str())
            .map_err(|_| invalid(format!("'{}' is not an agent ID", self.agent)))?;
        Ok(())
    }
}

/// A list of rules: each valid, IDs unique, at most [`MAX_AUTOMATIONS`]
pub(super) fn check_all(rules: &[Automation]) -> DomainResult<()> {
    if rules.len() > MAX_AUTOMATIONS {
        return Err(DomainError::invalid(
            "settings",
            "delegation.automations",
            format!("at most {MAX_AUTOMATIONS} automations"),
        ));
    }
    for (i, rule) in rules.iter().enumerate() {
        rule.check()?;
        if rules[..i].iter().any(|other| other.id == rule.id) {
            return Err(DomainError::invalid(
                "settings",
                "delegation.automations",
                format!("'{}' is listed twice", rule.id),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_is_one_line_of_work_and_an_agent() {
        let rule = Automation::new("a1", "  Supplier   invoices\nto pay ", "bookkeeper").unwrap();
        assert_eq!(rule.work, "Supplier invoices to pay");
        assert!(Automation::new("a1", "  ", "bookkeeper").is_err());
        assert!(Automation::new("A 1", "Invoices", "bookkeeper").is_err());
        assert!(Automation::new("a1", "Invoices", "Not An Id").is_err());
        assert!(Automation::new("a1", &"x".repeat(MAX_WORK_CHARS + 1), "bookkeeper").is_err());
    }

    #[test]
    fn a_list_has_unique_ids_and_a_cap() {
        let rule = Automation::new("a1", "Invoices", "bookkeeper").unwrap();
        assert!(check_all(std::slice::from_ref(&rule)).is_ok());
        assert!(check_all(&[rule.clone(), rule.clone()]).is_err());
        let many: Vec<Automation> = (0..=MAX_AUTOMATIONS)
            .map(|i| Automation::new(&format!("a{i}"), "Invoices", "bookkeeper").unwrap())
            .collect();
        assert!(check_all(&many).is_err());
    }
}
