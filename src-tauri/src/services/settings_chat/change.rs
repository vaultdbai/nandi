//! `settings_change`: the model asks, the person decides, the same services
//! Settings calls make the change.
//!
//! A change is checked three times with one function ([`plan`]): before
//! the person sees a card (`check`), when the card is made (`gate`, which
//! writes Nandi's own `before` and `after` into it) and when the approved
//! call runs (`apply`, which also refuses if the setting no longer equals
//! `before`). Validation itself lives in the domain's `Settings` and the
//! services, never here.

use serde_json::{json, Map, Value};

use crate::db::PlannedCall;
use crate::engine::ToolOutcome;
use crate::services::builtin_agents::DEFAULT_AGENT;
use crate::services::domain::policy::{Request, Subject};
use crate::services::domain::settings::Theme;
use crate::services::domain::{ModelRef, Settings};
use crate::services::repo_store::RepoStore;
use crate::services::AppState;

/// The sections a change may name
pub const SECTIONS: [&str; 3] = ["appearance", "models", "budget"];

/// A section of Settings Nandi may change
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Models,
    Budget,
}

impl Section {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim() {
            "appearance" => Ok(Self::Appearance),
            "models" => Ok(Self::Models),
            "budget" => Ok(Self::Budget),
            other => Err(format!(
                "'{other}' isn't a section you can change: use appearance, models or budget."
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::Models => "models",
            Self::Budget => "budget",
        }
    }

    /// The fields of the section, by the names the tool takes
    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Appearance => &["theme", "palette", "language"],
            Self::Models => &["defaultModel"],
            Self::Budget => &["runTokens", "treeTokens"],
        }
    }
}

/// What a change does: Nandi's own words for the card
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub section: Section,
    /// The changed fields as they are now
    pub before: Map<String, Value>,
    /// The changed fields as they will be, validated
    pub after: Map<String, Value>,
}

/// Every field of `section` as it is now (pure read of the gold copy)
pub fn current(store: &RepoStore, section: Section) -> Map<String, Value> {
    let settings = store.read(|repo| repo.settings().clone());
    values_of(&settings, section)
}

fn values_of(settings: &Settings, section: Section) -> Map<String, Value> {
    let mut map = Map::new();
    match section {
        Section::Appearance => {
            map.insert("theme".into(), json!(settings.theme().as_str()));
            map.insert("palette".into(), json!(settings.palette()));
            map.insert("language".into(), json!(settings.language()));
        }
        Section::Models => {
            map.insert(
                "defaultModel".into(),
                json!(settings.default_model().to_string()),
            );
        }
        Section::Budget => {
            let budget = settings.budget();
            map.insert("runTokens".into(), json!(budget.run_tokens));
            map.insert("treeTokens".into(), json!(budget.tree_tokens));
        }
    }
    map
}

/// `text` or `null` (to clear): a palette or language
fn text_or_null(field: &str, value: &Value) -> Result<Option<String>, String> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text.trim().to_string())),
        _ => Err(format!("'{field}' must be text, or null to clear it.")),
    }
}

fn tokens(field: &str, value: &Value) -> Result<u32, String> {
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| format!("'{field}' must be a whole number of tokens."))
}

/// The managed policies' model ceiling, for every agent that follows the
/// default model (Nandi and each agent that sets none): one the policy
/// refuses would break that agent's next run
fn model_allowed(store: &RepoStore, model: &str) -> Result<(), String> {
    let policies = store.policies()?;
    let request = Request {
        model: Some(model.to_string()),
        ..Request::default()
    };
    // Nandi first (always one), then every other agent that sets no model
    let mut followers: Vec<(String, Vec<String>)> = vec![(
        DEFAULT_AGENT.to_string(),
        store
            .agent(DEFAULT_AGENT)
            .map(|agent| agent.tags())
            .unwrap_or_default(),
    )];
    followers.extend(store.read(|repo| {
        repo.agents()
            .filter(|agent| agent.id().as_str() != DEFAULT_AGENT && agent.model().is_none())
            .map(|agent| (agent.id().to_string(), agent.tags()))
            .collect::<Vec<_>>()
    }));
    for (id, tags) in &followers {
        let subject = Subject { agent: id, tags };
        policies
            .effective(&request, &subject)?
            .allows_model(model)
            .map_err(|by| {
                format!("The policy '{by}' doesn't allow the model {model} (for the agent {id}).")
            })?;
    }
    Ok(())
}

/// The fields of `changes` that differ from now, validated. Errors say
/// what is wrong, for the model to read.
pub fn normalize(
    store: &RepoStore,
    section: Section,
    changes: &Value,
) -> Result<Map<String, Value>, String> {
    let Some(changes) = changes.as_object().filter(|c| !c.is_empty()) else {
        return Err("'changes' must name at least one field to set.".to_string());
    };
    if let Some(unknown) = changes
        .keys()
        .find(|k| !section.fields().contains(&k.as_str()))
    {
        return Err(format!(
            "'{unknown}' isn't a field of {}: use {}.",
            section.as_str(),
            section.fields().join(", ")
        ));
    }
    let now = store.read(|repo| repo.settings().clone());
    // Applied to a copy, so the domain's own checks decide
    let mut next = now.clone();
    match section {
        Section::Appearance => {
            if let Some(theme) = changes.get("theme") {
                let theme = theme.as_str().ok_or("'theme' must be text.")?;
                next.set_theme(Theme::parse(theme.trim()).map_err(|e| e.to_string())?);
            }
            if let Some(palette) = changes.get("palette") {
                next.set_palette(text_or_null("palette", palette)?)
                    .map_err(|e| e.to_string())?;
            }
            if let Some(language) = changes.get("language") {
                next.set_language(text_or_null("language", language)?)
                    .map_err(|e| e.to_string())?;
            }
        }
        Section::Models => {
            let model = changes["defaultModel"]
                .as_str()
                .ok_or("'defaultModel' must be text like 'claude:claude-sonnet-5'.")?;
            let model = ModelRef::parse(model).map_err(|e| e.to_string())?;
            model_allowed(store, &model.to_string())?;
            next.set_default_model(model);
        }
        Section::Budget => {
            let mut budget = now.budget();
            if let Some(run) = changes.get("runTokens") {
                budget.run_tokens = tokens("runTokens", run)?;
            }
            if let Some(tree) = changes.get("treeTokens") {
                budget.tree_tokens = tokens("treeTokens", tree)?;
            }
            next.set_budget(budget).map_err(|e| e.to_string())?;
        }
    }
    let (was, will) = (values_of(&now, section), values_of(&next, section));
    let changed: Map<String, Value> = will
        .into_iter()
        .filter(|(field, value)| changes.contains_key(field) && was.get(field) != Some(value))
        .collect();
    if changed.is_empty() {
        return Err("Those settings already have those values: nothing to change.".to_string());
    }
    Ok(changed)
}

/// What a call would change, from its `section` and `changes`: checked
/// before the person sees a card
pub fn plan(store: &RepoStore, args: &Value) -> Result<Plan, String> {
    let section = Section::parse(args.get("section").and_then(Value::as_str).unwrap_or(""))?;
    let after = normalize(store, section, args.get("changes").unwrap_or(&Value::Null))?;
    let now = current(store, section);
    let before = after
        .keys()
        .map(|field| {
            (
                field.clone(),
                now.get(field).cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    Ok(Plan {
        section,
        before,
        after,
    })
}

/// Every `settings_change` call waits for the person, and its card shows
/// Nandi's own `before` and `after`, whatever the model sent. Called once
/// the step is planned, before any call runs.
pub fn gate(store: &RepoStore, calls: &mut [PlannedCall]) {
    for call in calls.iter_mut().filter(|c| super::is_change(&c.tool)) {
        call.requires_approval = true;
        let planned = plan(store, &call.args).ok();
        if !call.args.is_object() {
            call.args = json!({});
        }
        if let Some(args) = call.args.as_object_mut() {
            match planned {
                Some(plan) => {
                    args.insert("section".into(), json!(plan.section.as_str()));
                    args.insert("before".into(), Value::Object(plan.before));
                    args.insert("after".into(), Value::Object(plan.after));
                }
                // The check refuses it before any card
                None => {
                    args.insert("before".into(), json!({}));
                    args.insert("after".into(), json!({}));
                }
            }
        }
    }
}

fn done(result: String) -> ToolOutcome {
    ToolOutcome {
        result,
        is_error: false,
    }
}

fn failed(result: String) -> ToolOutcome {
    ToolOutcome {
        result,
        is_error: true,
    }
}

/// Runs a call the person approved: refused when the setting changed since
/// the card was made, else saved by the service Settings uses
pub async fn apply(state: &AppState, args: &Value) -> ToolOutcome {
    match try_apply(state, args).await {
        Ok(summary) => done(summary),
        Err(e) => failed(e),
    }
}

async fn try_apply(state: &AppState, args: &Value) -> Result<String, String> {
    let section = Section::parse(args.get("section").and_then(Value::as_str).unwrap_or(""))?;
    let (Some(before), Some(after)) = (
        args.get("before").and_then(Value::as_object),
        args.get("after").and_then(Value::as_object),
    ) else {
        return Err("The approved card has no before and after: nothing was changed.".to_string());
    };
    let store = state.store();
    let now = current(store, section);
    if before
        .iter()
        .any(|(field, value)| now.get(field) != Some(value))
    {
        return Err(
            "That setting changed since you asked: nothing was changed. Read it again and ask again if it is still wanted."
                .to_string(),
        );
    }
    // The same checks as before the card: the policies may have moved
    let after = normalize(store, section, &Value::Object(after.clone()))?;
    match section {
        Section::Appearance => {
            let mut preferences = crate::services::preferences::load_preferences(state).await?;
            if let Some(theme) = after.get("theme").and_then(Value::as_str) {
                preferences.theme = theme.to_string();
            }
            if let Some(palette) = after.get("palette") {
                preferences.palette = palette.as_str().map(str::to_string);
            }
            if let Some(language) = after.get("language") {
                preferences.language = language.as_str().map(str::to_string);
            }
            crate::services::preferences::save_preferences(state, preferences).await?;
        }
        Section::Models => {
            let model = after
                .get("defaultModel")
                .and_then(Value::as_str)
                .unwrap_or_default();
            crate::services::llm_keys::set_default_model(state, model.to_string()).await?;
        }
        Section::Budget => {
            use crate::services::orchestrator::budget;
            let mut caps = budget::settings(state);
            if let Some(run) = after.get("runTokens") {
                caps.run_tokens = tokens("runTokens", run)?;
            }
            if let Some(tree) = after.get("treeTokens") {
                caps.tree_tokens = tokens("treeTokens", tree)?;
            }
            budget::save_settings(state, caps).await?;
        }
    }
    let summary = after
        .iter()
        .map(|(field, value)| format!("{field} is now {value}"))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!(
        "Done: {summary}. Link to the page: {}",
        super::link(match section {
            Section::Budget => "models",
            other => other.as_str(),
        })
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::events::tests::RecordingSink;
    use std::sync::Arc;

    fn call(args: Value) -> PlannedCall {
        PlannedCall {
            id: "c1".into(),
            tool: super::super::SETTINGS_CHANGE.into(),
            args,
            requires_approval: false,
        }
    }

    #[tokio::test]
    async fn the_card_s_before_and_after_are_nandi_s_own() {
        let state = AppState::for_tests(vec![]);
        let mut calls = vec![call(json!({
            "section": "appearance",
            "changes": { "theme": "dark" },
            "reason": "Easier on the eyes",
            "before": { "theme": "dark" },
            "after": { "theme": "light", "language": "xx" }
        }))];
        gate(state.store(), &mut calls);
        assert!(calls[0].requires_approval);
        assert_eq!(calls[0].args["before"], json!({ "theme": "system" }));
        assert_eq!(calls[0].args["after"], json!({ "theme": "dark" }));
        assert_eq!(calls[0].args["reason"], "Easier on the eyes");
        state.shutdown();
    }

    #[tokio::test]
    async fn a_call_that_fails_its_check_still_waits_and_shows_nothing() {
        let state = AppState::for_tests(vec![]);
        let mut calls = vec![call(json!({
            "section": "appearance",
            "changes": { "theme": "purple" },
            "after": { "theme": "dark" }
        }))];
        gate(state.store(), &mut calls);
        assert!(calls[0].requires_approval);
        assert_eq!(calls[0].args["after"], json!({}));
        assert!(plan(state.store(), &calls[0].args).is_err());
        state.shutdown();
    }

    #[tokio::test]
    async fn values_are_checked_before_any_card() {
        let state = AppState::for_tests(vec![]);
        let store = state.store();
        let bad = |section: &str, changes: Value| {
            plan(store, &json!({ "section": section, "changes": changes })).unwrap_err()
        };
        assert!(bad("appearance", json!({ "theme": "purple" })).contains("purple"));
        assert!(bad("appearance", json!({ "colour": "red" })).contains("isn't a field"));
        assert!(bad("appearance", json!({ "palette": "Not A Palette!" })).contains("palette"));
        assert!(bad("appearance", json!({})).contains("at least one field"));
        assert!(bad("models", json!({ "defaultModel": "nope" })).contains("provider"));
        assert!(bad("budget", json!({ "runTokens": 0 })).contains("budget"));
        assert!(bad("budget", json!({ "runTokens": "many" })).contains("whole number"));
        assert!(bad("trust", json!({ "x": 1 })).contains("isn't a section"));
        // Already so: nothing to ask
        assert!(bad("appearance", json!({ "theme": "system" })).contains("nothing to change"));
        state.shutdown();
    }

    #[tokio::test]
    async fn a_model_a_policy_refuses_is_refused_before_any_card() {
        let state = AppState::for_tests(vec![]);
        state
            .store()
            .repos()
            .policies
            .save(
                "only-claude",
                "---
applies_to: ['*']
models: { allow: ['claude:*'] }
---
Only Claude models.
",
            )
            .unwrap();
        let refused = plan(
            state.store(),
            &json!({ "section": "models", "changes": { "defaultModel": "gpt:gpt-5" } }),
        );
        assert!(refused.is_err(), "{refused:?}");
        let why = refused.unwrap_err();
        assert!(why.contains("doesn't allow the model"), "{why}");
        let allowed = plan(
            state.store(),
            &json!({ "section": "models", "changes": { "defaultModel": "claude:claude-haiku-4-5" } }),
        );
        assert!(allowed.is_ok(), "{allowed:?}");
        state.shutdown();
    }

    #[tokio::test]
    async fn a_policy_for_other_agents_still_bounds_the_default_model() {
        let state = AppState::for_tests(vec![]);
        // Not Nandi: an agent that follows the default model
        let path = state.store().layout().agent_md_path("writer");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "---
name: Writer
---
Write.
",
        )
        .unwrap();
        state
            .store()
            .commit(crate::services::domain::EntityKind::Agent, "writer")
            .unwrap();
        state
            .store()
            .repos()
            .policies
            .save(
                "writers-claude-only",
                "---
applies_to: [writer]
models: { allow: ['claude:*'] }
---
Writers use Claude.
",
            )
            .unwrap();
        let refused = plan(
            state.store(),
            &json!({ "section": "models", "changes": { "defaultModel": "gpt:gpt-5" } }),
        );
        let why = refused.unwrap_err();
        assert!(
            why.contains("writers-claude-only") && why.contains("writer"),
            "{why}"
        );
        state.shutdown();
    }

    #[tokio::test]
    async fn an_approved_change_lands_in_settings_and_announces_it() {
        let recorder = Arc::new(RecordingSink::default());
        let state = AppState::for_tests(vec![recorder.clone()]);
        let mut calls = vec![call(json!({
            "section": "appearance",
            "changes": { "theme": "dark", "palette": "aurora" },
            "reason": "Night"
        }))];
        gate(state.store(), &mut calls);
        let outcome = apply(&state, &calls[0].args).await;
        assert!(!outcome.is_error, "{}", outcome.result);
        let yaml = std::fs::read_to_string(state.store().layout().settings_path()).unwrap();
        assert!(
            yaml.contains("theme: dark") && yaml.contains("palette: aurora"),
            "{yaml}"
        );
        assert!(recorder.names().contains(&"repo://settings-updated"));

        // The budget and the default model go through their own services
        let mut calls = vec![call(json!({
            "section": "budget",
            "changes": { "runTokens": 1_000_000 }
        }))];
        gate(state.store(), &mut calls);
        assert!(!apply(&state, &calls[0].args).await.is_error);
        assert_eq!(
            crate::services::orchestrator::budget::settings(&state).run_tokens,
            1_000_000
        );
        let mut calls = vec![call(json!({
            "section": "models",
            "changes": { "defaultModel": "claude:claude-haiku-4-5" }
        }))];
        gate(state.store(), &mut calls);
        assert!(!apply(&state, &calls[0].args).await.is_error);
        assert_eq!(
            state
                .store()
                .read(|repo| repo.settings().default_model().to_string()),
            "claude:claude-haiku-4-5"
        );
        state.shutdown();
    }

    #[tokio::test]
    async fn a_setting_changed_since_the_card_is_not_overwritten() {
        let state = AppState::for_tests(vec![]);
        let mut calls = vec![call(json!({
            "section": "appearance",
            "changes": { "theme": "dark" }
        }))];
        gate(state.store(), &mut calls);
        // The person sets it themselves before answering the card
        let mut preferences = crate::services::preferences::load_preferences(&state)
            .await
            .unwrap();
        preferences.theme = "light".into();
        crate::services::preferences::save_preferences(&state, preferences)
            .await
            .unwrap();
        let outcome = apply(&state, &calls[0].args).await;
        assert!(outcome.is_error);
        assert!(outcome.result.contains("changed since you asked"));
        let theme = state.store().read(|repo| repo.settings().theme());
        assert_eq!(theme, Theme::Light);
        state.shutdown();
    }
}
