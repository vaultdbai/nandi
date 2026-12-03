//! The words of a known fix, in English, for Nandi when it reads the
//! problems itself (the app shows the same words in the user's language
//! from `locales/*.json`, `help.topics.<id>`).

use std::collections::HashMap;
use std::sync::OnceLock;

/// A help topic's title and answer
pub struct Suggestion {
    pub title: &'static str,
    pub answer: &'static str,
}

fn english() -> &'static HashMap<String, String> {
    static EN: OnceLock<HashMap<String, String>> = OnceLock::new();
    EN.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../locales/en.json"))
            .expect("locales/en.json is valid")
    })
}

/// What help topic `id` says, if the locale has it
pub fn suggestion(id: &str) -> Option<Suggestion> {
    let words = english();
    Some(Suggestion {
        title: words.get(&format!("help.topics.{id}.title"))?,
        answer: words.get(&format!("help.topics.{id}.answer"))?,
    })
}
