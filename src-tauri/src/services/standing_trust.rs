//! Settings › Trust: every standing yes in one place, read from where each
//! is kept, each removable through its own service. This module only
//! gathers: it grants nothing, and it is not a file (anything that could
//! write such a file would grant trust).
//!
//! | Group                    | Kept in                                    | Removed by                    |
//! | ------------------------ | ------------------------------------------ | ----------------------------- |
//! | A phone trusted to act   | `own_device_trust` (state.db)              | `set_own_device_trust` false  |
//! | An agent's sign-in       | `lock_box_sign_ins` (state.db)             | `remove_lock_box_sign_in`     |
//! | Auto-approve rules       | the `intake.autoApprove` setting           | `set_auto_approve_rules`      |
//! | Connector access         | `settings.yaml`, `settings.local.yaml`     | `revoke_connector_access`     |
//! | Lock box keys' rules     | `lock_box_keys` (state.db)                 | Settings › Lock box           |
//! | Trackers always allowed  | `browser_tracker_grants` (state.db)        | `remove_tracker_grant`        |

use serde::Serialize;
use specta::Type;

use crate::services::domain::lock_box::LockLevel;
use crate::services::grants::GrantInfo;
use crate::services::intake::rules::AutoApproveRule;
use crate::services::lock_box::sign_in::SignInView;
use crate::services::own_devices::store as devices;
use crate::services::pilots::trackers::{self, TrackerGrant};
use crate::services::AppState;

/// A paired phone trusted with one action, without a yes each time
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PhoneTrust {
    pub device_id: String,
    pub device_name: String,
    /// The tool it may do (`todo_done`)
    pub tool: String,
    #[specta(type = f64)]
    pub granted_at: i64,
}

/// A Lock box key's rules: who may use it where (edited in Settings › Lock box)
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyTrust {
    pub name: String,
    pub hosts: Vec<String>,
    pub agents: Vec<String>,
    pub lock: LockLevel,
}

/// Every standing yes, by where it is kept
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TrustOverview {
    pub phones: Vec<PhoneTrust>,
    pub sign_ins: Vec<SignInView>,
    pub auto_approve: Vec<AutoApproveRule>,
    pub connector_access: Vec<GrantInfo>,
    pub keys: Vec<KeyTrust>,
    pub trackers: Vec<TrackerGrant>,
}

/// Gathers every standing yes from where it is kept
pub async fn overview(state: &AppState) -> Result<TrustOverview, String> {
    let phones = state
        .db()
        .call(|conn| devices::all_trust(conn))
        .await?
        .into_iter()
        .map(|row| PhoneTrust {
            device_id: row.device_id,
            device_name: row.device_name,
            tool: row.tool,
            granted_at: row.granted_at,
        })
        .collect();
    let keys = crate::services::lock_box::overview(state)
        .await?
        .keys
        .into_iter()
        .map(|key| KeyTrust {
            name: key.name,
            hosts: key.rules.hosts,
            agents: key.rules.agents,
            lock: key.rules.lock,
        })
        .collect();
    Ok(TrustOverview {
        phones,
        sign_ins: crate::services::lock_box::sign_in::allowed(state).await?,
        auto_approve: crate::services::intake::get_rules(state).await?,
        connector_access: state.grants().list(),
        keys,
        trackers: trackers::granted(state).await?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::domain::grant::{ConnectorGrant, GrantAccess, GrantScope};
    use crate::services::intake::rules::RuleMatch;
    use crate::services::lock_box::tests::{add_key, rules, state_with_agent, AGENT};

    async fn pair_and_trust(state: &AppState) {
        state
            .db()
            .call(|conn| {
                conn.execute(
                    "INSERT INTO own_devices (device_id, name, state, created_at)
                     VALUES ('device.1', 'Ada''s phone', 'active', 1)",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let tool = crate::services::gateway::todos::tool::DONE;
        let trusted = state
            .db()
            .call(move |conn| devices::trust(conn, "device.1", tool, 42))
            .await
            .unwrap();
        assert!(trusted);
    }

    fn rule() -> AutoApproveRule {
        serde_json::from_value(serde_json::json!({
            "id": "r1",
            "match": { "kind": "emailDomain", "domain": "chase.com" },
            "actions": ["start"],
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn every_standing_yes_shows_up_and_a_removed_one_goes() {
        let state = state_with_agent();
        let empty = overview(&state).await.unwrap();
        assert!(empty.phones.is_empty() && empty.sign_ins.is_empty());
        assert!(empty.auto_approve.is_empty() && empty.connector_access.is_empty());
        assert!(empty.keys.is_empty() && empty.trackers.is_empty());

        // The key first: with a phone paired, unlocking would ask it
        add_key(&state, "github", rules(&["api.github.com"], LockLevel::Ask)).await;
        pair_and_trust(&state).await;
        crate::services::lock_box::sign_in::allow(&state, AGENT.into(), "github.com".into())
            .await
            .unwrap();
        crate::services::intake::set_rules(&state, vec![rule()])
            .await
            .unwrap();
        let grant = ConnectorGrant {
            agent: AGENT.into(),
            connector: "gmail".into(),
            access: GrantAccess::Read,
            mailboxes: Vec::new(),
        };
        state.grants().grant(grant, GrantScope::Local).unwrap();
        trackers::allow(
            &state,
            AGENT.into(),
            "no-run".into(),
            "ad.doubleclick.net".into(),
            true,
        )
        .await
        .unwrap();

        let all = overview(&state).await.unwrap();
        assert_eq!(all.phones.len(), 1);
        assert_eq!(all.phones[0].device_name, "Ada's phone");
        assert_eq!(all.phones[0].granted_at, 42);
        assert_eq!(all.sign_ins[0].site, "github.com");
        assert!(matches!(
            &all.auto_approve[0].matcher,
            RuleMatch::EmailDomain { domain } if domain == "chase.com"
        ));
        assert_eq!(all.connector_access[0].connector, "gmail");
        assert_eq!(all.keys[0].name, "github");
        assert_eq!(all.keys[0].hosts, ["api.github.com"]);
        assert_eq!(all.trackers[0].host, "ad.doubleclick.net");
        assert_eq!(all.trackers[0].agent_id, AGENT);
        let shown = serde_json::to_string(&all).unwrap();
        assert!(!shown.contains(crate::services::lock_box::tests::VALUE));

        // Each removed through its own service
        let tool = crate::services::gateway::todos::tool::DONE;
        state
            .db()
            .call(move |conn| devices::untrust(conn, "device.1", tool))
            .await
            .unwrap();
        crate::services::lock_box::sign_in::remove(&state, AGENT.into(), "github.com".into())
            .await
            .unwrap();
        crate::services::intake::set_rules(&state, Vec::new())
            .await
            .unwrap();
        crate::services::access::revoke(&state, all.connector_access[0].clone())
            .await
            .unwrap();
        trackers::remove(&state, AGENT.into(), "ad.doubleclick.net".into())
            .await
            .unwrap();
        let left = overview(&state).await.unwrap();
        assert!(left.phones.is_empty() && left.sign_ins.is_empty());
        assert!(left.auto_approve.is_empty() && left.connector_access.is_empty());
        assert!(left.trackers.is_empty());
        assert_eq!(left.keys.len(), 1, "keys are changed in the Lock box");
        state.shutdown();
    }
}
