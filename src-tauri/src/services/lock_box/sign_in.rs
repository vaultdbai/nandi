//! Browser sign-in with a saved password: the browser pilot's
//! `browser_fill_login {site}` asks here for the login, and the host types
//! it into the page (`pilots::fill_login`). The model never sees either
//! value.
//!
//! ```text
//! browser_fill_login {site} ─▶ the page's address, read by Nandi
//!   ─▶ login(agent, site, page):
//!        a site name (a host, or `*.` and its names)?     no ─▶ refused
//!        the page is that site, https (`page_is_site`)?   no ─▶ refused, recorded
//!        the box unlocked?                                no ─▶ refused, recorded
//!        one password saved for the site?                 no ─▶ refused
//!        "Always allow <agent> to sign in to <site>"?   yes ─▶ go on
//!          else a card on the computer (Allow once, Always allow), in the
//!          agent's run, waits ≤ 10 min; never for a phone's run
//!        opened with the box key ─▶ recorded ─▶ the browser fills it
//! ```
//!
//! The same login serves a site behind HTTP basic auth: the browser answers
//! its sign-in popup instead of filling a form (`SignInUse::HttpBasic`). The
//! checks are the same, and so is the entry: a plain login, with or without
//! its "HTTP basic" switch (that one is for agents' fetches and registries).

use std::time::Duration;

use serde::Serialize;
use specta::Type;

use super::{approvals, keychain_entry, store, RECORD_KIND};
use crate::db;
use crate::services::domain::lock_box::{host_matches, normalize_bound_host, page_is_site};
use crate::services::domain::lock_box_vault::{self as crypto, SealedKind};
use crate::services::inbox::audit::{self, Decided};
use crate::services::pilots::fill_login::{Login, SignIn, SignInUse};
use crate::services::{AppState, WeakAppState};

/// The tool of a sign-in's card
pub const CARD_TOOL: &str = "lock_box_sign_in";
/// How long a fill waits for its card
const ASK_WAIT: Duration = Duration::from_secs(10 * 60);
/// Who allowed a sign-in the person always allows
const ALWAYS: &str = "Lock box rule (always allowed)";

/// A sign-in the person always allows, for Settings › Lock box
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SignInView {
    pub agent_id: String,
    pub site: String,
    #[specta(type = f64)]
    pub granted_at: i64,
}

/// The site as kept: a host or a `*.` pattern (the shared site rules, so a
/// pasted address is reduced and a public suffix is refused)
fn site_name(site: &str) -> Result<String, String> {
    normalize_bound_host(site).map_err(|_| {
        format!(
            "'{}' isn't a site name, like github.com or *.github.com",
            site.trim()
        )
    })
}

/// Every sign-in always allowed
pub async fn allowed(state: &AppState) -> Result<Vec<SignInView>, String> {
    Ok(state
        .db()
        .call(|conn| store::sign_ins(conn))
        .await?
        .into_iter()
        .map(|row| SignInView {
            agent_id: row.agent_id,
            site: row.site,
            granted_at: row.granted_at,
        })
        .collect())
}

/// "Always allow `agent` to sign in to `site`" (the card's second button)
pub async fn allow(state: &AppState, agent: String, site: String) -> Result<(), String> {
    let site = site_name(&site)?;
    state.store().require_agent(&agent)?;
    let (a, s, now) = (agent.clone(), site.clone(), db::now_ms());
    state
        .db()
        .call(move |conn| store::allow_sign_in(conn, &a, &s, now))
        .await?;
    audit::record(
        state,
        Decided::new(RECORD_KIND, "sign-in", "always allowed")
            .subject(format!("agent '{agent}' signs in to {site} without asking")),
    );
    Ok(())
}

/// Removes an "Always allow": the next fill asks again
pub async fn remove(state: &AppState, agent: String, site: String) -> Result<(), String> {
    let (a, s) = (agent.clone(), site.clone());
    let removed = state
        .db()
        .call(move |conn| store::remove_sign_in(conn, &a, &s))
        .await?;
    if !removed {
        return Err(format!(
            "'{agent}' isn't always allowed to sign in to {site}"
        ));
    }
    audit::record(
        state,
        Decided::new(RECORD_KIND, "sign-in", "no longer always allowed")
            .subject(format!("agent '{agent}' asks before signing in to {site}")),
    );
    Ok(())
}

fn refused(site: &str, why: &str) -> String {
    format!("Couldn't sign in to {site}: {why}")
}

/// What the record says about one fill
fn record(
    state: &AppState,
    run_id: Option<&str>,
    decision: &str,
    agent: &str,
    site: &str,
    by: &str,
    note: &str,
) {
    audit::record(
        state,
        Decided::new(RECORD_KIND, run_id.unwrap_or("no run"), decision)
            .subject(format!("sign-in for agent '{agent}' to {site}"))
            .by(by.to_string())
            .note(Some(note)),
    );
}

/// The login saved for `site`, if `agent` may fill it on the page at
/// `page` now. Asks the person first unless they always allow it.
pub async fn login(
    state: &AppState,
    agent: &str,
    site: &str,
    page: &reqwest::Url,
    purpose: SignInUse,
) -> Result<Login, String> {
    let shown = site.trim().to_string();
    let site = site_name(site).map_err(|why| refused(&shown, &why))?;
    let run = {
        let agent = agent.to_string();
        state
            .db()
            .call(move |conn| db::active_agent_run(conn, &agent))
            .await
            .ok()
            .flatten()
    };
    let run_id = run.as_ref().map(|r| r.id.as_str());
    let host = page.host_str().unwrap_or_default().to_string();
    if !page_is_site(&site, page) {
        record(
            state,
            run_id,
            "refused",
            agent,
            &site,
            "Lock box rules",
            &format!("the page was {host}"),
        );
        return Err(refused(
            &site,
            &format!(
                "the page is {host}, not {site}. A saved password fills only on its own site, over https"
            ),
        ));
    }
    if state.lock_box().box_key().is_none() {
        record(
            state,
            run_id,
            "refused",
            agent,
            &site,
            "Lock box rules",
            "the Lock box is locked",
        );
        return Err(refused(&site, super::BOX_LOCKED));
    }
    let saved: Vec<store::EntryRow> = state
        .db()
        .call(|conn| store::logins(conn))
        .await?
        .into_iter()
        .filter(|row| {
            // The login's own site, or a `*.` login covering the host asked for
            row.site().is_some_and(|saved| {
                saved == site || (!site.starts_with("*.") && host_matches(saved, &site))
            })
        })
        .collect();
    let row = match saved.as_slice() {
        [row] => row.clone(),
        [] => {
            return Err(refused(
                &site,
                "no password for it is saved in the Lock box",
            ))
        }
        more => {
            return Err(refused(
                &site,
                &format!(
                    "{} passwords are saved for it. Keep one in the Lock box",
                    more.len()
                ),
            ))
        }
    };
    // From here the login's own site (a `*.` pattern, maybe) is the site
    let site = row.site().unwrap_or(&site).to_string();
    let (a, s) = (agent.to_string(), site.clone());
    let always = state
        .db()
        .call(move |conn| store::sign_in_allowed(conn, &a, &s))
        .await?;
    let by = if always {
        ALWAYS.to_string()
    } else {
        ask(state, agent, &site, &host, run.as_ref()).await?
    };
    // Locked while the person was asked: nothing is filled
    let Some(key) = state.lock_box().box_key() else {
        return Err(refused(&site, super::BOX_LOCKED));
    };
    let unreadable = || {
        refused(
            &site,
            "its saved login doesn't open with this Lock box: import it again",
        )
    };
    let sealed_username = row.username.as_deref().ok_or_else(unreadable)?;
    let username = crypto::open(
        &key,
        &row.keychain_id,
        SealedKind::Username,
        sealed_username,
    )
    .map_err(|_| unreadable())?;
    let password = match state.secrets().read(&keychain_entry(&row.keychain_id)) {
        Ok(Some(sealed)) => crypto::open(&key, &row.keychain_id, SealedKind::Password, &sealed)
            .map_err(|_| unreadable())?,
        _ => {
            return Err(refused(
                &site,
                "its password isn't in the keychain any more",
            ))
        }
    };
    record(
        state,
        run_id,
        "filled",
        agent,
        &site,
        &by,
        match purpose {
            SignInUse::Form => "the browser fills the username and password",
            SignInUse::HttpBasic => "the browser answers the site's HTTP sign-in",
        },
    );
    Ok(Login { username, password })
}

/// The card: Allow once, or Always allow. Never for a phone's run, never
/// outside a run, and not again in a run where the person said no.
async fn ask(
    state: &AppState,
    agent: &str,
    site: &str,
    host: &str,
    run: Option<&crate::model::RunSummary>,
) -> Result<String, String> {
    let run_id = run.map(|r| r.id.as_str());
    if super::phone_run(run) {
        record(
            state,
            run_id,
            "refused",
            agent,
            site,
            "Lock box rules",
            "asked from a phone",
        );
        return Err(refused(
            site,
            "a sign-in that asks first is never allowed for an ask from a phone",
        ));
    }
    let Some(run) = run else {
        return Err(refused(
            site,
            "it asks first, and there is no run to ask in",
        ));
    };
    let (id, s) = (run.id.clone(), site.to_string());
    let declined = state
        .db()
        .call(move |conn| db::run_approvals_for_tool(conn, &id, CARD_TOOL))
        .await
        .unwrap_or_default()
        .iter()
        .any(|row| {
            matches!(
                row.status,
                crate::model::ApprovalStatus::Rejected | crate::model::ApprovalStatus::Expired
            ) && row.args["site"] == s.as_str()
        });
    if declined {
        return Err(refused(
            site,
            "the person didn't allow it earlier in this task. Don't ask for it again",
        ));
    }
    let agent_name = state
        .store()
        .agent(agent)
        .map(|a| a.name().to_string())
        .unwrap_or_else(|_| agent.to_string());
    let card = serde_json::json!({
        "title": format!("{agent_name} wants to sign in to {site}"),
        "agent": agent,
        "site": site,
        "host": host,
    });
    match approvals::ask(
        state,
        run,
        approvals::CALL_PREFIX,
        CARD_TOOL,
        card,
        ASK_WAIT,
    )
    .await
    {
        approvals::Answer::Approved(by) => Ok(by),
        approvals::Answer::Declined(by) => {
            let by = by.unwrap_or_else(|| "nobody: the card expired".to_string());
            record(
                state,
                Some(&run.id),
                "refused",
                agent,
                site,
                &by,
                "declined on its card",
            );
            Err(refused(
                site,
                "the person didn't allow it. Don't ask for it again in this task",
            ))
        }
    }
}

/// The browser's way to the Lock box
pub struct SignInDesk(pub WeakAppState);

#[async_trait::async_trait]
impl SignIn for SignInDesk {
    async fn login(
        &self,
        agent: &str,
        site: &str,
        page: &reqwest::Url,
        purpose: SignInUse,
    ) -> Result<Login, String> {
        let state = self.0.upgrade().ok_or("Nandi is closing")?;
        login(&state, agent, site, page, purpose).await
    }
}

/// For tests: a username and password as the tests compare them
#[cfg(test)]
pub(crate) fn plain(login: &Login) -> (String, String) {
    (login.username.to_string(), login.password.to_string())
}
