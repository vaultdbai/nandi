//! The built-in help guide: short answers to common questions (install
//! Docker, connect a model, join a relay, what agents, groups and the
//! Inbox are, where things are) for when no model can answer. The free
//! trial may be used up, paused or unreachable, the computer offline, or
//! there's no key yet; Nandi still helps with the basics.
//!
//! It's a small content file ([`guide.json`](guide.json)) and a keyword
//! matcher, and it stays out of the model path: when a model exists, the
//! model answers. The file holds each topic's ID, its keywords in every
//! language the app speaks (en, fr, es, ar, ja) and its links (navigation
//! targets such as `settings:computer`, or `url:` pages). The answers'
//! words live with the UI's other strings (`locales/*.json`,
//! `help.topics.<id>`), so they're translated like everything else.
//!
//! A topic about a feature a build may leave out names it in `needs`
//! (`freeTrial`, `publicRelay`): without that feature ([`Offered`]) the
//! topic is never listed or matched, so the guide never sends anyone to
//! something this Nandi doesn't have.
//!
//! Matching: the question is lowercased and French accents folded; each
//! keyword found adds its length to its topic's score (Latin keywords must
//! stand as words, an optional plural `s` allowed; Arabic and Japanese
//! ones match anywhere, as words aren't spaced the same way). The best
//! score wins; ties go to the topic listed first.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::services::problems::{self, Problem};

/// How many other matching topics an answer suggests
const MAX_RELATED: usize = 3;

/// A place in the app (or a page on the web) a topic points to
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HelpLink {
    /// `settings:<section>[:<focus>]`, `network:<tab>`, `agents`,
    /// `library`, `automations`, `inbox`, `home`, `settings`, or
    /// `url:<https://...>`
    pub target: String,
    /// The link's words: `help.links.<label>` in the locales
    pub label: String,
}

/// One topic of the guide; its title and answer are
/// `help.topics.<id>.title` and `.answer` in the locales
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HelpTopic {
    pub id: String,
    pub links: Vec<HelpLink>,
    /// Names the answer quotes that differ per home (`{{agentsNetwork}}`,
    /// `{{harnessNetwork}}`), so a fix names this Nandi's real ones
    pub values: std::collections::BTreeMap<String, String>,
}

/// The per-home names every answer may quote ([`HelpTopic::values`])
fn home_values() -> std::collections::BTreeMap<String, String> {
    [
        (
            "agentsNetwork",
            crate::services::egress::relay::agent_network(),
        ),
        (
            "harnessNetwork",
            crate::services::harness::gateway::NETWORK.to_string(),
        ),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value))
    .collect()
}

/// Why the guide answered instead of a model
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum HelpReason {
    /// No model can be called (no key, sign-in or usable trial)
    NoModel,
    /// A model was tried and failed (`detail` says how)
    ModelFailed,
}

/// The guide's answer to a question
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HelpAnswer {
    /// The topic that matches best, if any
    pub topic: Option<HelpTopic>,
    /// Other topics: the next best matches, or every topic when none matched
    pub related: Vec<HelpTopic>,
    pub reason: HelpReason,
    /// The model's error, for `ModelFailed`
    pub detail: Option<String>,
    /// What is wrong on this computer now (Home lists the same), each with
    /// its fix in `topic` or `related` when the fix is known
    pub problems: Vec<Problem>,
}

#[derive(Debug, Deserialize)]
struct GuideFile {
    topics: Vec<GuideTopic>,
}

/// A feature a build may leave out
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Feature {
    /// The free trial (`llm_trial::offered`)
    FreeTrial,
    /// VaultDB.ai's public relay (`relay::public::offered`)
    PublicRelay,
}

/// Which of the features a build may leave out this Nandi has
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offered {
    pub free_trial: bool,
    pub public_relay: bool,
}

impl Offered {
    /// What this build or run has
    pub fn here() -> Self {
        Self {
            free_trial: crate::services::llm_trial::offered(),
            public_relay: crate::services::relay::public::offered(),
        }
    }

    fn has(self, feature: Feature) -> bool {
        match feature {
            Feature::FreeTrial => self.free_trial,
            Feature::PublicRelay => self.public_relay,
        }
    }
}

#[derive(Debug, Deserialize)]
struct GuideTopic {
    id: String,
    /// The feature the topic is about, when a build may leave it out
    #[serde(default)]
    needs: Option<Feature>,
    /// Keywords per language (`en`, `fr`, `es`, `ar`, `ja`)
    keywords: std::collections::BTreeMap<String, Vec<String>>,
    links: Vec<HelpLink>,
    /// Scales the score; generic topics (where things are) weigh less
    #[serde(default = "full_weight")]
    weight: f32,
}

fn full_weight() -> f32 {
    1.0
}

impl GuideTopic {
    fn shown(&self, offered: Offered) -> bool {
        self.needs.is_none_or(|feature| offered.has(feature))
    }

    fn topic(&self) -> HelpTopic {
        HelpTopic {
            id: self.id.clone(),
            links: self.links.clone(),
            values: home_values(),
        }
    }

    fn score(&self, text: &str) -> f32 {
        let found: usize = self
            .keywords
            .values()
            .flatten()
            .map(|keyword| fold(keyword))
            .filter(|keyword| contains_keyword(text, keyword))
            .map(|keyword| keyword.chars().count())
            .sum();
        found as f32 * self.weight
    }
}

/// The guide, read once from the file built into the app
fn guide() -> &'static GuideFile {
    static GUIDE: OnceLock<GuideFile> = OnceLock::new();
    GUIDE.get_or_init(|| {
        serde_json::from_str(include_str!("guide.json")).expect("help/guide.json is valid")
    })
}

/// Every topic this Nandi has, in the guide's order
pub fn topics() -> Vec<HelpTopic> {
    topics_for(Offered::here())
}

fn topics_for(offered: Offered) -> Vec<HelpTopic> {
    guide()
        .topics
        .iter()
        .filter(|topic| topic.shown(offered))
        .map(GuideTopic::topic)
        .collect()
}

/// Lowercase, French and Spanish accents folded, typographic apostrophes plain
fn fold(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' | 'á' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' => 'i',
            'ô' | 'ö' | 'ó' => 'o',
            'ù' | 'û' | 'ü' | 'ú' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            '’' | '‘' => '\'',
            other => other,
        })
        .collect()
}

/// Latin-script keywords must stand as words; others match anywhere
fn contains_keyword(text: &str, keyword: &str) -> bool {
    if keyword.is_empty() {
        return false;
    }
    let latin = |c: char| (c as u32) < 0x0250;
    if !keyword.chars().all(latin) {
        return text.contains(keyword);
    }
    text.match_indices(keyword).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let mut after = text[at + keyword.len()..].chars();
        // Another script right next to it ("Dockerを") is a boundary too
        let boundary = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() && latin(c)));
        let next = after.next();
        boundary(before) && (boundary(next) || (next == Some('s') && boundary(after.next())))
    })
}

/// The topics that match `question`, best first
fn ranked(question: &str, offered: Offered) -> Vec<&'static GuideTopic> {
    let text = fold(question);
    let mut scored: Vec<(usize, f32, &GuideTopic)> = guide()
        .topics
        .iter()
        .enumerate()
        .filter(|(_, topic)| topic.shown(offered))
        .map(|(order, topic)| (order, topic.score(&text), topic))
        .filter(|(_, score, _)| *score > 0.0)
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    scored.into_iter().map(|(_, _, topic)| topic).collect()
}

/// The guide's answer to `question`: the best topic and a few others, or
/// every topic when nothing matches
pub fn answer(question: &str, reason: HelpReason, detail: Option<String>) -> HelpAnswer {
    let offered = Offered::here();
    let answer = answer_for(question, reason, detail, offered);
    with_problems(answer, problems::list(), offered)
}

/// `answer` with what is wrong on this computer: a user whose question
/// matches nothing is pointed to the fix for the newest problem, and the
/// fixes for the others come first among the related topics
fn with_problems(mut answer: HelpAnswer, problems: Vec<Problem>, offered: Offered) -> HelpAnswer {
    let shown = topics_for(offered);
    let mut fixes: Vec<HelpTopic> = Vec::new();
    for problem in &problems {
        let topic = problem
            .help_topic
            .as_ref()
            .and_then(|id| shown.iter().find(|t| &t.id == id));
        if let Some(topic) = topic.filter(|t| !fixes.contains(t)) {
            fixes.push(topic.clone());
        }
    }
    if answer.topic.is_none() && !fixes.is_empty() {
        answer.topic = Some(fixes.remove(0));
    }
    let best = answer.topic.clone();
    let others = std::mem::take(&mut answer.related);
    answer.related = fixes
        .into_iter()
        .chain(others)
        .filter(|t| Some(t) != best.as_ref())
        .fold(Vec::new(), |mut all, topic| {
            if !all.contains(&topic) {
                all.push(topic);
            }
            all
        });
    answer.problems = problems;
    answer
}

fn answer_for(
    question: &str,
    reason: HelpReason,
    detail: Option<String>,
    offered: Offered,
) -> HelpAnswer {
    let ranked = ranked(question, offered);
    let (topic, related) = match ranked.split_first() {
        Some((best, rest)) => (
            Some(best.topic()),
            rest.iter().take(MAX_RELATED).map(|t| t.topic()).collect(),
        ),
        None => (None, topics_for(offered)),
    };
    HelpAnswer {
        topic,
        related,
        reason,
        detail,
        problems: Vec::new(),
    }
}

pub mod tool;

#[cfg(test)]
mod tests;
