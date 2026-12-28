//! Studio's image tools: "make me an agent that uses our python image"
//! ends with the agent saved on the right image, ready and tested, with no
//! trip to Settings › Image. Nandi only lists facts and runs the check; the
//! model picks the candidates and the user confirms one (see the
//! `build-an-agent` guide).
//!
//! - `nandi_list_images`: the images on this computer. Read-only.
//! - `nandi_inspect_image`: what one local image declares it expects
//!   (variables, labels, ports, start command). Read-only; values whose
//!   names look like secrets are never returned.
//! - `nandi_check_image`: gets a saved agent's image ready (the download and
//!   Nandi's layer) and runs a quick test in it. It changes this computer,
//!   so every call waits for the user's OK ([`gate`]).

use serde_json::{json, Value};

use crate::db::PlannedCall;
use crate::services::domain::agent::image_ref;
use crate::services::images::layer;
use crate::services::AppState;

pub const LIST_IMAGES: &str = "nandi_list_images";
pub const INSPECT_IMAGE: &str = "nandi_inspect_image";
pub const CHECK_IMAGE: &str = "nandi_check_image";

/// Images listed at most, newest first
const MAX_IMAGES: usize = 100;

/// Checking an image downloads and builds: it always asks
pub fn gate(calls: &mut [PlannedCall]) {
    for call in calls.iter_mut().filter(|c| c.tool == CHECK_IMAGE) {
        call.requires_approval = true;
    }
}

fn image_arg(args: &Value) -> Result<String, String> {
    let image = args
        .get("image")
        .and_then(Value::as_str)
        .map(str::to_string);
    image_ref("image", image)?.ok_or_else(|| "image is required".to_string())
}

/// `nandi_list_images`. Docker not running comes back as plain text the
/// model can pass on: the agent can still be saved with the image and
/// checked later.
pub async fn list() -> Result<Value, String> {
    let images = layer::local_images().await.map_err(|e| {
        format!("{e} The agent can still be saved with the image, and checked later.")
    })?;
    Ok(listing(&images))
}

fn listing(images: &[layer::LocalImage]) -> Value {
    json!({
        "count": images.len(),
        "shown": images.len().min(MAX_IMAGES),
        "images": images
            .iter()
            .take(MAX_IMAGES)
            .map(|image| json!({
                "reference": image.reference,
                "sizeMb": image.size_bytes / 1_000_000,
                "created": image.created,
                "nandiReady": image.nandi_ready,
            }))
            .collect::<Vec<_>>(),
    })
}

/// `nandi_inspect_image`
pub async fn inspect(args: &Value) -> Result<Value, String> {
    let reference = image_arg(args)?;
    let inputs = layer::inspect_inputs(&reference).await?;
    Ok(serde_json::to_value(inputs).unwrap_or_default())
}

/// `nandi_check_image`, after the user approved it. The agent is saved
/// first: its ID names the agent in the problem a failure leaves on Home, and
/// a check of an agent that doesn't exist would leave one nobody can clear.
pub async fn check(state: &AppState, args: &Value) -> Result<Value, String> {
    let reference = image_arg(args)?;
    let agent_id = args
        .get("agent_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or("agent_id is required: save the agent first, then check its image")?;
    if !state.store().read(|repo| repo.agent(agent_id).is_some()) {
        return Err(format!(
            "No agent '{agent_id}' yet. Save the agent first, then check its image."
        ));
    }
    // The user's own image gets Nandi's layer; one that has it runs as it is
    let checked = layer::check_agent_image(agent_id, None, Some(reference)).await?;
    Ok(serde_json::to_value(checked).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::images::layer::LocalImage;

    #[test]
    fn only_the_check_waits_for_the_user() {
        let call = |tool: &str| PlannedCall {
            id: "c1".into(),
            tool: tool.into(),
            args: json!({}),
            requires_approval: false,
        };
        let mut calls = [call(LIST_IMAGES), call(INSPECT_IMAGE), call(CHECK_IMAGE)];
        gate(&mut calls);
        let waiting: Vec<bool> = calls.iter().map(|c| c.requires_approval).collect();
        assert_eq!(waiting, [false, false, true]);
    }

    #[test]
    fn a_bad_image_reference_is_refused_before_docker() {
        for bad in ["-v /:/host", "--privileged", "has space:1", "", "  "] {
            assert!(image_arg(&json!({"image": bad})).is_err(), "{bad:?}");
        }
        assert!(image_arg(&json!({})).is_err());
        assert_eq!(
            image_arg(&json!({"image": " registry.corp:5000/team/python:3.12 "})).unwrap(),
            "registry.corp:5000/team/python:3.12"
        );
    }

    #[tokio::test]
    async fn the_check_needs_a_saved_agent() {
        let state = AppState::for_tests(vec![]);
        let missing_id = check(&state, &json!({"image": "python:3.12"})).await;
        assert!(missing_id.unwrap_err().contains("agent_id"));
        let unsaved = check(&state, &json!({"image": "python:3.12", "agent_id": "nope"})).await;
        assert!(unsaved.unwrap_err().contains("Save the agent first"));
        let bad = check(&state, &json!({"image": "-x", "agent_id": "nope"})).await;
        assert!(bad.is_err());
    }

    #[test]
    fn the_listing_is_capped_and_says_how_many_there_are() {
        let images: Vec<LocalImage> = (0..150)
            .map(|n| LocalImage {
                reference: format!("img{n}:1"),
                size_bytes: 5_000_000,
                created: 1000 - n,
                nandi_ready: n == 0,
            })
            .collect();
        let value = listing(&images);
        assert_eq!(value["count"], 150);
        assert_eq!(value["shown"], 100);
        assert_eq!(value["images"].as_array().unwrap().len(), 100);
        assert_eq!(value["images"][0]["nandiReady"], true);
        assert_eq!(value["images"][0]["sizeMb"], 5);
    }
}
