//! `settings_read`: the person's settings as Nandi may see them, with a
//! link to each section's page. Read-only, on the host.
//!
//! Never a key, a token or a secret reference: a provider shows only
//! whether it has a key, a registry only its URL and kind.

use serde_json::{json, Map, Value};

use super::change::{current, Section};
use crate::engine::ToolOutcome;
use crate::services::repo_store::RepoStore;
use crate::services::AppState;

/// The sections a read may name
pub const SECTIONS: [&str; 4] = ["appearance", "models", "budget", "packages"];

/// The Settings page each section lives on (the budget is under Models)
fn page(section: &str) -> &'static str {
    match section {
        "appearance" => "appearance",
        "packages" => "packages",
        _ => "models",
    }
}

/// A registry address without what may carry a secret: no sign-in in the
/// address (`user:token@`), no query string, no fragment. Addresses may
/// come without a scheme (`github.com/acme/registry`), so it is cut as text.
fn plain_address(address: &str) -> String {
    let address = address.trim();
    let address = address.split(['?', '#']).next().unwrap_or_default();
    let (scheme, rest) = address
        .split_once("://")
        .map_or(("", address), |(scheme, rest)| (scheme, rest));
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = authority.rsplit('@').next().unwrap_or_default();
    if scheme.is_empty() {
        format!("{host}{path}")
    } else {
        format!("{scheme}://{host}{path}")
    }
}

/// The registries, by URL and kind (never their sign-in)
fn registries(store: &RepoStore) -> Value {
    let list = store.read(|repo| repo.settings().registries());
    json!(list
        .iter()
        .map(|r| json!({ "url": plain_address(&r.url), "kind": r.kind.as_str() }))
        .collect::<Vec<_>>())
}

/// One section's values and its link. `has_key`: which providers have a
/// key, for the models section.
pub fn section_values(store: &RepoStore, section: &str, has_key: Option<Value>) -> Value {
    let mut values: Map<String, Value> = match section {
        "appearance" => current(store, Section::Appearance),
        "models" => current(store, Section::Models),
        "budget" => current(store, Section::Budget),
        _ => {
            let mut map = Map::new();
            map.insert("registries".into(), registries(store));
            map
        }
    };
    if section == "models" {
        if let Some(has_key) = has_key {
            values.insert("providers".into(), has_key);
        }
    }
    values.insert("link".into(), json!(super::link(page(section))));
    Value::Object(values)
}

/// Each keyed provider with "has a key: yes or no", never the key
async fn providers(state: &AppState) -> Value {
    match crate::services::llm_keys::get_llm_key_status(state).await {
        Ok(status) => json!(status
            .iter()
            .map(|s| json!({ "provider": s.provider, "hasKey": s.configured }))
            .collect::<Vec<_>>()),
        Err(_) => json!("unknown: the key store couldn't be read"),
    }
}

/// Runs the tool
pub async fn call(state: &AppState, args: &Value) -> ToolOutcome {
    let wanted = args.get("section").and_then(Value::as_str).map(str::trim);
    let sections: Vec<&str> = match wanted {
        None | Some("") => SECTIONS.to_vec(),
        Some(name) if SECTIONS.contains(&name) => vec![name],
        Some(other) => {
            return ToolOutcome {
                result: format!(
                    "'{other}' isn't a section I can read: use {}.",
                    SECTIONS.join(", ")
                ),
                is_error: true,
            }
        }
    };
    let has_key = if sections.contains(&"models") {
        Some(providers(state).await)
    } else {
        None
    };
    let body: Map<String, Value> = sections
        .into_iter()
        .map(|name| {
            (
                name.to_string(),
                section_values(state.store(), name, has_key.clone()),
            )
        })
        .collect();
    ToolOutcome {
        result: Value::Object(body).to_string(),
        is_error: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::llm_keys::{set_llm_api_key, KeyedProvider};

    #[tokio::test]
    async fn the_read_never_holds_a_key_or_a_secret_reference() {
        let state = AppState::for_tests(vec![]);
        set_llm_api_key(&state, KeyedProvider::OpenAi, "sk-very-secret-key".into())
            .await
            .unwrap();
        let outcome = call(&state, &json!({})).await;
        assert!(!outcome.is_error, "{}", outcome.result);
        let text = outcome.result;
        assert!(!text.contains("sk-very-secret-key"), "{text}");
        for forbidden in ["secret_ref", "secretRef", "nandi.llm.", "_api_key"] {
            assert!(!text.contains(forbidden), "{forbidden} in {text}");
        }
        let body: Value = serde_json::from_str(&text).unwrap();
        let providers = body["models"]["providers"].as_array().unwrap();
        assert!(providers
            .iter()
            .any(|p| p["provider"] == "openAi" && p["hasKey"] == true));
        assert!(providers.iter().any(|p| p["hasKey"] == false));
        assert_eq!(body["appearance"]["theme"], "system");
        assert_eq!(body["appearance"]["link"], "nandi://settings/appearance");
        assert_eq!(body["budget"]["link"], "nandi://settings/models");
        assert!(body["packages"]["registries"][0]["url"]
            .as_str()
            .unwrap()
            .contains("nandi-registry"));
        state.shutdown();
    }

    #[test]
    fn a_registry_address_loses_its_sign_in_query_and_fragment() {
        assert_eq!(
            plain_address("https://bot:s3cret@registry.example.com/index.json?token=abc#x"),
            "https://registry.example.com/index.json"
        );
        assert_eq!(
            plain_address("https://registry.example.com/a/b"),
            "https://registry.example.com/a/b"
        );
        // Without a scheme, as the default registry is written
        assert_eq!(
            plain_address("bot:s3cret@github.com/acme/registry?x=1"),
            "github.com/acme/registry"
        );
        assert!(!plain_address("not a url?token=abc").contains("abc"));
    }

    #[tokio::test]
    async fn an_unknown_section_lists_the_known_ones() {
        let state = AppState::for_tests(vec![]);
        let outcome = call(&state, &json!({ "section": "lockBox" })).await;
        assert!(outcome.is_error);
        assert!(outcome
            .result
            .contains("appearance, models, budget, packages"));
        let one = call(&state, &json!({ "section": "budget" })).await;
        let body: Value = serde_json::from_str(&one.result).unwrap();
        assert_eq!(body.as_object().unwrap().len(), 1);
        state.shutdown();
    }
}
