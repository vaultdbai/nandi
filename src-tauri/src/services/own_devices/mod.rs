//! The person's own devices (protocol 8): a phone paired with this Nandi
//! through the relay, which may see the Inbox and approve or decline from
//! anywhere. Settings › Your devices. See `docs/developer/own-devices.md`
//! for the contract the phone web app follows.
//!
//! - **Pairing** happens only here. [`OwnDevices::start_pairing`] asks the
//!   relay for a device and a single-use code (`DeviceOp::Pair`) and shows
//!   a QR code of the [`PairingInvite`]. The phone claims the code with
//!   its own keys; the relay tells us (`DeviceClaimed`), and the screen
//!   shows the phone's key fingerprint. Once the person sees it matches
//!   the phone's screen and picks a PIN, [`OwnDevices::confirm`] sends
//!   `DeviceOp::Confirm` with those keys and keeps the PIN as a slow hash
//!   ([`pin`]).
//! - **Envelopes** from a device are opened here with the device's
//!   confirmed keys ([`OwnDevices::on_envelope`]): one from an unknown,
//!   unconfirmed or revoked device, sealed for someone else or not signed
//!   by the device, or with a `seq` at or below the last one taken (a
//!   replay), is dropped unanswered. The content is a small command set
//!   ([`wire`]): the Inbox's approvals and to-dos, approve, decline, and
//!   asking Nandi ([`chat`]).
//! - **Asking from a device** is the person's own message: it starts or
//!   continues one of the device's chats with Nandi, and the run's record
//!   says "Asked from <device name>". Whatever the run does still goes
//!   through approvals. The PIN is needed once per [`session`]; the phone
//!   polls `chat` for the answer.
//! - **Every approve and decline carries the PIN**, checked here. Wrong
//!   PINs count; [`pin::MAX_TRIES`] in a row lock the device until the
//!   desktop unlocks it. The riskiest approvals are refused from a device
//!   ([`desktop_only`]): "approve this on your computer". The decisions
//!   record names the device (`inbox::audit::on_device`).
//! - **Revoking** removes the device here first (its envelopes are
//!   dropped at once), then at the relay. A device the relay has that this
//!   Nandi doesn't know is revoked there when the list is read.
//!
//! Without a relay the calls answer `RelayUnavailable` (unlocking is
//! local and still works); a relay one version older answers
//! `RelayNeedsUpdate` and nothing is sent ([`RelayFeature::OwnDevices`]).

pub mod chat;
pub mod controls;
pub mod desktop_only;
pub mod inbox;
pub mod pin;
pub mod session;
pub mod store;
pub mod wire;

#[cfg(all(test, feature = "relay-tests"))]
mod tests;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use nandi_protocol::{
    is_device_id, DeviceOp, DeviceOutcome, DeviceState, Envelope, OwnDevice, PairingInvite,
    PublicKeys, SealPurpose, SealedFor, DEVICE_NOT_FOUND,
};
use nandi_seal::DeviceKeys;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::db::{now_ms, Db};
use crate::model::ApprovalDecision;
use crate::services::events::{self, EventBus, NandiEvent};
use crate::services::relay::client_api::DeviceSignal;
use crate::services::relay::device_keys::DeviceKeyring;
use crate::services::relay::features::RelayNeedsUpdate;
use crate::services::relay::{RelayClient, RelayFeature, RelayUnavailable};
use crate::services::AppState;

use chat::{AppChat, Asker, PhoneChat};
use inbox::{AppInbox, PhoneInbox};
use session::Sessions;
use store::{DeviceRow, RowState};
use wire::{codes, Answer, Command, PhoneApproval, PhoneTodo, Read, Reply};

/// Where a phone opens its pairing: the invite rides in the fragment, so
/// it never reaches the site's server
pub const PAIRING_LINK: &str = "https://vaultdb.ai/pair#";

/// The longest device name, in characters
const MAX_NAME_CHARS: usize = 40;

/// `devices://changed`: a device was claimed, confirmed, locked, unlocked
/// or revoked
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OwnDevicesChanged {
    pub device_id: Option<String>,
}

impl NandiEvent for OwnDevicesChanged {
    const NAME: &'static str = "devices://changed";
}

/// Where a device stands, as Settings › Your devices shows it
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum DeviceStatus {
    /// The QR code is shown; no phone claimed it yet
    Pairing,
    /// A phone claimed it: compare its fingerprint, then confirm
    Claimed,
    Active,
    /// Too many wrong PINs: unlock it here
    Locked,
}

/// One device in Settings › Your devices
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub device_id: String,
    pub name: String,
    pub status: DeviceStatus,
    /// The phone's key fingerprint (`3F2A 91C0 7B44 E1D9`), once claimed
    pub fingerprint: Option<String>,
    pub paired_at: Option<f64>,
    /// When this Nandi or the relay last heard from it
    pub last_seen_at: Option<f64>,
    pub online: bool,
    pub failed_pins: u32,
    /// How much it may ask (Phone Controls)
    pub ask_level: controls::AskLevel,
    /// What the person trusts it to do without a yes (migration 015)
    pub trusted: Vec<String>,
}

/// An approval of a phone's ask the person may also trust that phone with
/// from now on ("Always allow from <phone>")
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TrustOffer {
    pub device_id: String,
    pub device_name: String,
    pub tool: String,
}

/// Settings › Your devices
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DevicesOverview {
    /// `false`: no relay (the screen asks to connect)
    pub connected: bool,
    /// The relay is too old for devices (the screen says it needs an update)
    pub relay_needs_update: bool,
    pub devices: Vec<DeviceView>,
}

/// A pairing just opened: shown once
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PairingView {
    pub device_id: String,
    pub name: String,
    pub invite: PairingInvite,
    /// What the QR code holds: [`PAIRING_LINK`] and the invite
    pub link: String,
    /// The QR code, as an SVG document
    pub qr_svg: String,
    pub expires_at: f64,
}

/// What became of one envelope from a device
#[derive(Debug, Clone, PartialEq)]
pub enum Handled {
    Answered(Reply),
    /// Not answered, and why
    Dropped(&'static str),
}

/// This instance's keys
pub type KeySource = Arc<dyn Fn() -> Result<DeviceKeys, String> + Send + Sync>;

/// Envelopes are handled one at a time, so `seq` and the PIN count can't race
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The next `seq` of an envelope we send: increasing, from the clock in
/// microseconds, so it keeps rising across restarts
fn next_seq() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = u64::try_from(chrono::Utc::now().timestamp_micros()).unwrap_or_default();
    let step = |last: u64| last.saturating_add(1).max(now);
    let previous = LAST
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
            Some(step(last))
        })
        .unwrap_or_default();
    step(previous)
}

/// How the decisions record names a device
/// The paired device run `run_id` was asked from, as a record names it
/// ("Ada's phone (device.…)"), if any
pub async fn device_of_run(db: &Db, run_id: &str) -> Option<String> {
    let run_id = run_id.to_string();
    db.call(move |conn| {
        let Some(run) = crate::db::get_run(conn, &run_id)? else {
            return Ok(None);
        };
        let Some(device) = controls::asked_from(&run) else {
            return Ok(None);
        };
        Ok(store::get(conn, device)?.map(|row| label(&row)))
    })
    .await
    .ok()
    .flatten()
}

fn label(row: &DeviceRow) -> String {
    format!("{} ({})", row.name, row.device_id)
}

fn fingerprint(keys: &PublicKeys) -> Option<String> {
    nandi_seal::fingerprint(keys).ok()
}

/// The person's devices, over one relay connection and `state.db`
#[derive(Clone)]
pub struct OwnDevices {
    relay: Option<Arc<dyn RelayClient>>,
    db: Db,
    me: String,
    keys: KeySource,
    bus: Option<EventBus>,
    inbox: Arc<dyn PhoneInbox>,
    chat: Arc<dyn PhoneChat>,
    sessions: Arc<Sessions>,
    /// How long a session lasts without an ask ([`session::IDLE_MS`])
    idle_ms: i64,
}

impl OwnDevices {
    pub fn new(
        relay: Option<Arc<dyn RelayClient>>,
        db: Db,
        me: String,
        keys: KeySource,
        bus: Option<EventBus>,
        inbox: Arc<dyn PhoneInbox>,
        chat: Arc<dyn PhoneChat>,
    ) -> Self {
        Self {
            relay,
            db,
            me,
            keys,
            bus,
            inbox,
            chat,
            sessions: Sessions::shared(),
            idle_ms: session::IDLE_MS,
        }
    }

    /// With sessions that lapse after `idle_ms` (tests)
    #[cfg(all(test, feature = "relay-tests"))]
    pub fn with_idle(mut self, idle_ms: i64) -> Self {
        self.idle_ms = idle_ms;
        self
    }

    pub fn of(state: &AppState) -> Result<Self, String> {
        let keyring = Arc::new(DeviceKeyring::new(state.secrets().clone()));
        Ok(Self::new(
            state.relay_client().cloned(),
            state.db().clone(),
            crate::services::network::local_instance_id(state.db())?,
            Arc::new(move || keyring.device_keys()),
            Some(state.bus().clone()),
            Arc::new(AppInbox::new(state.clone())),
            Arc::new(AppChat::new(state.clone())),
        ))
    }

    fn emit(&self, device_id: Option<&str>) {
        if let Some(bus) = &self.bus {
            events::emit(
                bus,
                &OwnDevicesChanged {
                    device_id: device_id.map(str::to_string),
                },
            );
        }
    }

    /// The relay, connected and new enough for devices
    fn relay(&self) -> Result<&Arc<dyn RelayClient>, String> {
        let relay = self
            .relay
            .as_ref()
            .filter(|relay| relay.status().connected)
            .ok_or_else(|| String::from(RelayUnavailable))?;
        if relay
            .status()
            .missing_features
            .contains(&RelayFeature::OwnDevices)
        {
            return Err(RelayNeedsUpdate.into());
        }
        Ok(relay)
    }

    async fn call(&self, op: DeviceOp) -> Result<DeviceOutcome, String> {
        self.relay()?.device_request(op).await
    }

    async fn rows(&self) -> Result<Vec<DeviceRow>, String> {
        self.db.call(|conn| store::list(conn)).await
    }

    async fn row(&self, device_id: &str) -> Result<Option<DeviceRow>, String> {
        let id = device_id.to_string();
        self.db.call(move |conn| store::get(conn, &id)).await
    }

    // -----------------------------------------------------------------
    // The desktop
    // -----------------------------------------------------------------

    /// Settings › Your devices. Lapsed codes and claims go; a device the
    /// relay has and this Nandi doesn't confirm is revoked there; one the
    /// relay no longer has goes here.
    pub async fn overview(&self) -> Result<DevicesOverview, String> {
        let relay = match self.relay() {
            Ok(relay) => relay,
            Err(e) => {
                return Ok(DevicesOverview {
                    connected: !RelayUnavailable::is(&e),
                    relay_needs_update: RelayNeedsUpdate::is(&e),
                    devices: Vec::new(),
                })
            }
        };
        let now = now_ms();
        self.db
            .call(move |conn| store::remove_lapsed(conn, now))
            .await?;
        let remote = match relay.device_request(DeviceOp::List).await? {
            DeviceOutcome::Devices { devices } => devices,
            DeviceOutcome::Refused { message, .. } => return Err(message),
            other => {
                return Err(format!(
                    "The relay answered something unexpected: {other:?}"
                ))
            }
        };
        let mut rows = self.rows().await?;
        self.reconcile(&mut rows, &remote).await;
        let mut devices: Vec<DeviceView> = rows
            .iter()
            .map(|row| view(row, remote.iter().find(|d| d.device_id == row.device_id)))
            .collect();
        let ids: Vec<String> = devices.iter().map(|d| d.device_id.clone()).collect();
        let trusted = self
            .db
            .call(move |conn| {
                ids.iter()
                    .map(|id| store::trusted_tools(conn, id))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .await?;
        for (device, trusted) in devices.iter_mut().zip(trusted) {
            device.trusted = trusted;
        }
        Ok(DevicesOverview {
            connected: true,
            relay_needs_update: false,
            devices,
        })
    }

    /// Brings our rows and the relay's list together (see [`Self::overview`])
    async fn reconcile(&self, rows: &mut Vec<DeviceRow>, remote: &[OwnDevice]) {
        for device in remote {
            let ours = rows.iter().find(|row| row.device_id == device.device_id);
            match (ours, device.state) {
                // A claim whose push we missed
                (Some(row), DeviceState::Claimed) if row.state != RowState::Active => {
                    if let Some(keys) = &device.public_keys {
                        let (id, keys) = (device.device_id.clone(), keys.clone());
                        let expires = device.expires_at.map(|at| at as i64);
                        let _ = self
                            .db
                            .call(move |conn| store::claimed(conn, &id, &keys, expires))
                            .await;
                    }
                }
                (Some(_), _) => {}
                // Active at the relay, unknown or unconfirmed here: we can't
                // check its PIN, so it goes
                (None, DeviceState::Active) => {
                    log::info!("Own devices: revoking {} (not ours)", device.device_id);
                    let _ = self
                        .call(DeviceOp::Revoke {
                            device_id: device.device_id.clone(),
                        })
                        .await;
                }
                (None, _) => {}
            }
        }
        for row in rows.iter() {
            let at_relay = remote.iter().any(|d| d.device_id == row.device_id);
            if !at_relay && row.state != RowState::Pairing {
                let id = row.device_id.clone();
                let _ = self.db.call(move |conn| store::remove(conn, &id)).await;
            }
        }
        if let Ok(fresh) = self.rows().await {
            *rows = fresh;
        }
    }

    /// Opens a pairing for a device the person calls `name`: the QR code
    /// to show, valid for a few minutes and only once
    pub async fn start_pairing(&self, name: &str) -> Result<PairingView, String> {
        crate::services::managed_policy::require_phone_pairing_allowed()?;
        let name = name.trim();
        let name = if name.is_empty() { "Phone" } else { name };
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(format!(
                "A device's name has at most {MAX_NAME_CHARS} characters"
            ));
        }
        let relay = self.relay()?.clone();
        let home_keys = (self.keys)()?.public_keys().clone();
        let relay_url = relay
            .status()
            .without_token()
            .relay_url
            .ok_or_else(|| String::from(RelayUnavailable))?;
        let (device_id, code, expires_at) = match self.call(DeviceOp::Pair).await? {
            DeviceOutcome::Pairing {
                device_id,
                code,
                expires_at,
            } => (device_id, code, expires_at),
            DeviceOutcome::Refused { code, message } => return Err(refusal(&code, &message)),
            other => {
                return Err(format!(
                    "The relay answered something unexpected: {other:?}"
                ))
            }
        };
        let (id, row_name) = (device_id.clone(), name.to_string());
        let now = now_ms();
        self.db
            .call(move |conn| store::open_pairing(conn, &id, &row_name, now, expires_at as i64))
            .await?;
        let invite = PairingInvite {
            relay_url,
            home_instance: self.me.clone(),
            home_keys,
            device_id: device_id.clone(),
            code,
            expires_at,
        };
        let json = serde_json::to_vec(&invite).map_err(|e| e.to_string())?;
        let link = format!("{PAIRING_LINK}{}", URL_SAFE_NO_PAD.encode(json));
        let qr_svg = qr_svg(&link)?;
        self.emit(Some(&device_id));
        Ok(PairingView {
            device_id,
            name: name.to_string(),
            invite,
            link,
            qr_svg,
            expires_at,
        })
    }

    /// The relay says a phone claimed one of our codes
    pub async fn on_claimed(&self, device: OwnDevice) {
        let Some(keys) = device.public_keys.clone() else {
            return;
        };
        let id = device.device_id.clone();
        let expires = device.expires_at.map(|at| at as i64);
        match self
            .db
            .call(move |conn| store::claimed(conn, &id, &keys, expires))
            .await
        {
            Ok(true) => self.emit(Some(&device.device_id)),
            Ok(false) => log::info!("Own devices: a claim for {} isn't ours", device.device_id),
            Err(e) => log::warn!("Own devices: {e}"),
        }
    }

    /// The person saw the fingerprints match and chose `pin`: the device
    /// may now reach this Nandi
    pub async fn confirm(&self, device_id: &str, pin: &str) -> Result<DeviceView, String> {
        if let Some(problem) = pin::problem(pin) {
            return Err(problem);
        }
        let row = self
            .row(device_id)
            .await?
            .filter(|row| row.state == RowState::Claimed)
            .ok_or("No phone waits to be confirmed for this pairing. Start again")?;
        let keys = row.keys.clone().ok_or("This phone hasn't sent its keys")?;
        let pin = pin.to_string();
        let hash = tokio::task::spawn_blocking(move || pin::hash(&pin))
            .await
            .map_err(|e| e.to_string())??;
        match self
            .call(DeviceOp::Confirm {
                device_id: device_id.to_string(),
                public_keys: keys,
            })
            .await?
        {
            DeviceOutcome::Done => {}
            DeviceOutcome::Refused { code, message } => return Err(refusal(&code, &message)),
            other => {
                return Err(format!(
                    "The relay answered something unexpected: {other:?}"
                ))
            }
        }
        let id = device_id.to_string();
        let now = now_ms();
        self.db
            .call(move |conn| store::activate(conn, &id, &hash, now))
            .await?;
        self.emit(Some(device_id));
        let row = self.row(device_id).await?.ok_or("The device went")?;
        Ok(view(&row, None))
    }

    /// Removes one device: here at once, then at the relay
    pub async fn revoke(&self, device_id: &str) -> Result<(), String> {
        let id = device_id.to_string();
        self.db.call(move |conn| store::remove(conn, &id)).await?;
        self.sessions.end(device_id);
        self.emit(Some(device_id));
        match self
            .call(DeviceOp::Revoke {
                device_id: device_id.to_string(),
            })
            .await?
        {
            DeviceOutcome::Refused { code, .. } if code == DEVICE_NOT_FOUND => Ok(()),
            DeviceOutcome::Refused { code, message } => Err(refusal(&code, &message)),
            _ => Ok(()),
        }
    }

    /// Removes every device: here at once, then at the relay
    pub async fn revoke_all(&self) -> Result<(), String> {
        self.db.call(|conn| store::remove_all(conn)).await?;
        self.emit(None);
        match self.call(DeviceOp::RevokeAll).await? {
            DeviceOutcome::Refused { code, message } => Err(refusal(&code, &message)),
            _ => Ok(()),
        }
    }

    /// Unlocks a device the wrong PINs locked, with a new PIN if one was
    /// chosen. Local: works without the relay.
    /// Sets how much a paired phone may ask (works offline: it's this
    /// computer's own rule, read at every tool call of its runs)
    pub async fn set_ask_level(
        &self,
        device_id: &str,
        level: controls::AskLevel,
    ) -> Result<(), String> {
        let id = device_id.to_string();
        let done = self
            .db
            .call(move |conn| store::set_ask_level(conn, &id, level))
            .await?;
        if !done {
            return Err("No such paired device".to_string());
        }
        self.emit(Some(device_id));
        Ok(())
    }

    /// Trusts a paired phone with `tool` (one on `controls::TRUSTABLE`), or
    /// no longer. Only from the computer: a phone has no call for it.
    pub async fn set_trust(
        &self,
        device_id: &str,
        tool: &str,
        trusted: bool,
    ) -> Result<(), String> {
        if trusted {
            crate::services::managed_policy::require_standing_approvals_allowed()?;
        }
        let (id, name) = (device_id.to_string(), tool.to_string());
        let done = self
            .db
            .call(move |conn| {
                if trusted {
                    store::trust(conn, &id, &name, now_ms())
                } else {
                    store::untrust(conn, &id, &name).map(|_| true)
                }
            })
            .await?;
        if !done {
            return Err(format!("A paired phone can't be trusted with {tool}"));
        }
        self.emit(Some(device_id));
        Ok(())
    }

    /// What approval `approval_id` lets the person trust, if anything: a
    /// waiting call of a run asked from a paired phone, of a kind on the
    /// fixed list (its arguments checked too, and for a note in My notes,
    /// the note as it is now: `store` is the gold copy that says where My
    /// notes is). `tool` is the kind.
    pub async fn trust_offer(
        &self,
        approval_id: &str,
        store: &crate::services::repo_store::RepoStore,
    ) -> Result<Option<TrustOffer>, String> {
        if !crate::services::managed_policy::standing_approvals_allowed() {
            return Ok(None);
        }
        let id = approval_id.to_string();
        let Some(approval) = self
            .db
            .call(move |conn| crate::db::get_approval(conn, &id))
            .await?
        else {
            return Ok(None);
        };
        let note = match crate::services::notes::written_note(&approval.tool, &approval.args) {
            Some(name) => {
                let store = store.clone();
                Some(
                    tokio::task::spawn_blocking(move || {
                        crate::services::notes::note_now(&store, &name)
                    })
                    .await
                    .unwrap_or(crate::services::notes::NoteNow::Unreadable),
                )
            }
            None => None,
        };
        self.db
            .call(move |conn| {
                let Some(kind) = controls::kind_of(&approval.tool, &approval.args, note.as_ref())
                else {
                    return Ok(None);
                };
                let Some(run) = crate::db::get_run(conn, &approval.run_id)? else {
                    return Ok(None);
                };
                let Some(device_id) = controls::asked_from(&run) else {
                    return Ok(None);
                };
                Ok(store::get(conn, device_id)?
                    .filter(|row| row.state == RowState::Active)
                    .map(|row| TrustOffer {
                        device_id: row.device_id,
                        device_name: row.name,
                        tool: kind.as_str().to_string(),
                    }))
            })
            .await
    }

    pub async fn unlock(&self, device_id: &str, new_pin: Option<String>) -> Result<(), String> {
        let hash = match new_pin.filter(|p| !p.is_empty()) {
            Some(pin) => {
                if let Some(problem) = pin::problem(&pin) {
                    return Err(problem);
                }
                Some(
                    tokio::task::spawn_blocking(move || pin::hash(&pin))
                        .await
                        .map_err(|e| e.to_string())??,
                )
            }
            None => None,
        };
        let id = device_id.to_string();
        let done = self
            .db
            .call(move |conn| store::unlock(conn, &id, hash.as_deref()))
            .await?;
        if !done {
            return Err("No such paired device".to_string());
        }
        self.sessions.end(device_id);
        self.emit(Some(device_id));
        Ok(())
    }

    // -----------------------------------------------------------------
    // A device's envelopes
    // -----------------------------------------------------------------

    /// Opens, checks and answers one envelope the relay forwarded
    pub async fn on_envelope(&self, envelope: Envelope) -> Result<Handled, String> {
        let _one = ONE_AT_A_TIME.lock().await;
        let sealed = envelope.sealed_for.clone();
        let device_id = sealed.from.clone();
        if sealed.purpose != SealPurpose::OwnDevice
            || sealed.to != self.me
            || sealed.task_id != device_id
            || !sealed.capability.is_empty()
            || !is_device_id(&device_id)
        {
            return Ok(Handled::Dropped("not an own-device envelope for us"));
        }
        let Some(row) = self.row(&device_id).await? else {
            return Ok(Handled::Dropped("not one of our devices (or revoked)"));
        };
        if row.state != RowState::Active {
            return Ok(Handled::Dropped("not confirmed on the desktop"));
        }
        let Some(keys) = row.keys.clone() else {
            return Ok(Handled::Dropped("no keys"));
        };
        let me = (self.keys)()?;
        let Ok(opened) = nandi_seal::open(&me, &envelope, &keys) else {
            return Ok(Handled::Dropped("didn't open with the device's keys"));
        };
        let (id, seq, now) = (device_id.clone(), sealed.seq, now_ms());
        if !self
            .db
            .call(move |conn| store::take_seq(conn, &id, seq, now))
            .await?
        {
            return Ok(Handled::Dropped("a replay"));
        }
        let (re, answer) = match wire::read(&opened.content) {
            Read::Unreadable => return Ok(Handled::Dropped("unreadable")),
            Read::Unknown { id } => (
                id,
                Answer::refused(
                    codes::UNKNOWN_COMMAND,
                    "A phone can see the Inbox, approve or decline, and ask Nandi. Do the rest on your computer.",
                ),
            ),
            Read::Call(call) => (call.id, self.answer(&row, call.command).await),
        };
        let reply = Reply { re, answer };
        self.send(&me, &row, &keys, &reply).await;
        Ok(Handled::Answered(reply))
    }

    async fn send(&self, me: &DeviceKeys, row: &DeviceRow, keys: &PublicKeys, reply: &Reply) {
        let Ok(bytes) = serde_json::to_vec(reply) else {
            return;
        };
        let sealed_for = SealedFor {
            task_id: row.device_id.clone(),
            seq: next_seq(),
            from: self.me.clone(),
            to: row.device_id.clone(),
            purpose: SealPurpose::OwnDevice,
            capability: String::new(),
        };
        let envelope = match nandi_seal::seal(me, keys, sealed_for, &bytes) {
            Ok(envelope) => envelope,
            Err(e) => return log::warn!("Own devices: couldn't seal the answer: {e}"),
        };
        if let Some(relay) = &self.relay {
            if let Err(e) = relay.send_own_envelope(envelope).await {
                log::info!("Own devices: the answer didn't go: {e}");
            }
        }
    }

    async fn answer(&self, row: &DeviceRow, command: Command) -> Answer {
        if row.is_locked() {
            return locked();
        }
        // A phone paired before the organization turned phones off does
        // nothing more: no Inbox, no approvals, no asks
        if crate::services::managed_policy::require_phone_pairing_allowed().is_err() {
            return Answer::refused(
                codes::DESKTOP_ONLY,
                "Phones are turned off by your organization's policy. Use Nandi on your computer.",
            );
        }
        match command {
            Command::Inbox => self.inbox_answer().await,
            Command::Approve { item_id, pin } => {
                self.decide(row, item_id, &pin, ApprovalDecision::Approved)
                    .await
            }
            Command::Decline { item_id, pin } => {
                self.decide(row, item_id, &pin, ApprovalDecision::Rejected)
                    .await
            }
            Command::TodoDone { item_id, pin } => self.todo_done(row, item_id, &pin).await,
            Command::TodoHand { item_id, pin } => self.todo_hand(row, item_id, &pin).await,
            Command::Ask { text, chat, pin } => self.ask(row, text, chat, pin).await,
            Command::Chat { chat, after } => self.read_chat(row, chat, after).await,
        }
    }

    /// The open to-do `item_id`, after the PIN: nothing is done, or told
    /// about the item, before it
    async fn open_todo(
        &self,
        row: &DeviceRow,
        item_id: &str,
        pin: &str,
    ) -> Result<PhoneTodo, Answer> {
        match self.check_pin(row, pin).await {
            Ok(None) => {}
            Ok(Some(refused)) => return Err(refused),
            Err(e) => return Err(Answer::refused(codes::FAILED, e)),
        }
        let todos = self
            .inbox
            .todos()
            .await
            .map_err(|e| Answer::refused(codes::FAILED, e))?;
        todos
            .into_iter()
            .find(|todo| todo.id == item_id)
            .ok_or_else(|| Answer::refused(codes::ITEM_NOT_FOUND, "That to-do isn't open any more"))
    }

    /// Marks an open to-do done, as its Done button does
    async fn todo_done(&self, row: &DeviceRow, item_id: String, pin: &str) -> Answer {
        if let Err(refused) = self.open_todo(row, &item_id, pin).await {
            return refused;
        }
        match self.inbox.todo_done(item_id.clone(), label(row)).await {
            Ok(()) => Answer::Decided {
                item_id,
                decision: "done".to_string(),
            },
            Err(e) => Answer::refused(codes::FAILED, e),
        }
    }

    /// Hands an open to-do to Nandi: an ask in a new chat of the device's,
    /// so its run keeps the device's Phone Controls, then the to-do
    /// follows that run
    async fn todo_hand(&self, row: &DeviceRow, item_id: String, pin: &str) -> Answer {
        let todo = match self.open_todo(row, &item_id, pin).await {
            Ok(todo) => todo,
            Err(refused) => return refused,
        };
        if todo.working {
            return Answer::refused(codes::FAILED, "An agent is on that to-do already");
        }
        if row.ask_level == controls::AskLevel::Off {
            return asks_off();
        }
        let asker = Asker {
            device_id: row.device_id.clone(),
            name: row.name.clone(),
        };
        let chat = chat::new_chat_id(&row.device_id);
        // The full sentence, not the phone's shortened title
        let text = match self.inbox.todo_text(item_id.clone()).await {
            Ok(Some(text)) => crate::services::gateway::todos::hand_off_text(&text),
            Ok(None) => {
                return Answer::refused(codes::ITEM_NOT_FOUND, "That to-do isn't open any more")
            }
            Err(e) => return Answer::refused(codes::FAILED, e),
        };
        let asked = match self.chat.ask(asker, chat, true, text).await {
            Ok(Some(asked)) => asked,
            Ok(None) => return chat_not_found(),
            Err(e) => return Answer::refused(codes::FAILED, e),
        };
        if let Err(e) = self
            .inbox
            .todo_handed(item_id, asked.run_id, label(row))
            .await
        {
            log::warn!("Own devices: the to-do didn't record its run: {e}");
        }
        Answer::Asked {
            chat: asked.chat,
            message_id: asked.message_id,
            queued: asked.queued,
        }
    }

    /// The person asks Nandi from the device: the PIN once per session
    /// first, then the chat
    async fn ask(
        &self,
        row: &DeviceRow,
        text: String,
        chat: Option<String>,
        pin: Option<String>,
    ) -> Answer {
        match pin.filter(|pin| !pin.is_empty()) {
            Some(pin) => match self.check_pin(row, &pin).await {
                Ok(None) => {}
                Ok(Some(refused)) => return refused,
                Err(e) => return Answer::refused(codes::FAILED, e),
            },
            None if self
                .sessions
                .is_open(&row.device_id, now_ms(), self.idle_ms) => {}
            None => {
                return Answer::refused(
                    codes::PIN_NEEDED,
                    "Type your PIN to ask Nandi from this phone.",
                )
            }
        }
        if row.ask_level == controls::AskLevel::Off {
            return asks_off();
        }
        let text = text.trim().to_string();
        if text.is_empty() {
            return Answer::refused(codes::ASK_INVALID, "Type what to ask Nandi.");
        }
        if text.chars().count() > wire::MAX_ASK_CHARS {
            return Answer::refused(
                codes::ASK_INVALID,
                format!(
                    "An ask from a phone has at most {} characters.",
                    wire::MAX_ASK_CHARS
                ),
            );
        }
        let (chat, new) = match chat {
            Some(chat) if chat::owns(&row.device_id, &chat) => (chat, false),
            Some(_) => return chat_not_found(),
            None => (chat::new_chat_id(&row.device_id), true),
        };
        let asker = Asker {
            device_id: row.device_id.clone(),
            name: row.name.clone(),
        };
        match self.chat.ask(asker, chat, new, text).await {
            Ok(Some(asked)) => {
                self.sessions.renew(&row.device_id, now_ms());
                Answer::Asked {
                    chat: asked.chat,
                    message_id: asked.message_id,
                    queued: asked.queued,
                }
            }
            Ok(None) => chat_not_found(),
            Err(e) => Answer::refused(codes::FAILED, e),
        }
    }

    /// One of the device's chats, after `after`. No PIN: like the Inbox,
    /// it is read only, and only the device's own chats are reached.
    async fn read_chat(&self, row: &DeviceRow, chat: String, after: Option<String>) -> Answer {
        if !chat::owns(&row.device_id, &chat) {
            return chat_not_found();
        }
        match self.chat.read(chat.clone(), after).await {
            Ok(Some(view)) => Answer::Chat {
                chat,
                messages: view.messages,
                working: view.working,
                waiting_for_approval: view.waiting_for_approval,
            },
            Ok(None) => chat_not_found(),
            Err(e) => Answer::refused(codes::FAILED, e),
        }
    }

    async fn inbox_answer(&self) -> Answer {
        let approvals = match self.inbox.approvals().await {
            Ok(approvals) => approvals,
            Err(e) => return Answer::refused(codes::FAILED, e),
        };
        let todos = self.inbox.todos().await.unwrap_or_default();
        let mut listed = Vec::new();
        for a in approvals.into_iter().take(wire::MAX_ITEMS) {
            let why = self.desktop_only(&a).await;
            listed.push((a, why));
        }
        Answer::Inbox {
            approvals: listed
                .into_iter()
                .map(|(a, why)| PhoneApproval {
                    desktop_only: why.map(str::to_string),
                    title: wire::short(&a.tool, wire::MAX_TITLE_CHARS),
                    detail: wire::short(&a.args.to_string(), wire::MAX_DETAIL_CHARS),
                    id: a.id,
                    agent: a.agent_id,
                    created_at: a.created_at,
                    expires_at: a.expires_at,
                })
                .collect(),
            todos: todos
                .into_iter()
                .take(wire::MAX_ITEMS)
                .collect::<Vec<PhoneTodo>>(),
        }
    }

    /// Why only the computer may approve `approval`, if so: what it does, or
    /// that a phone asked for it. Unsure counts as asked from a phone.
    async fn desktop_only(&self, approval: &crate::model::PendingApproval) -> Option<&'static str> {
        if let Some(why) = desktop_only::reason(&approval.tool, &approval.args) {
            return Some(why);
        }
        match self.inbox.asked_from_a_phone(approval.run_id.clone()).await {
            Ok(false) => None,
            Ok(true) | Err(_) => Some(desktop_only::ASKED_FROM_A_PHONE),
        }
    }

    /// The PIN first: nothing is decided, or told about the item, before it
    async fn decide(
        &self,
        row: &DeviceRow,
        item_id: String,
        pin: &str,
        decision: ApprovalDecision,
    ) -> Answer {
        match self.check_pin(row, pin).await {
            Ok(None) => {}
            Ok(Some(refused)) => return refused,
            Err(e) => return Answer::refused(codes::FAILED, e),
        }
        let approvals = match self.inbox.approvals().await {
            Ok(approvals) => approvals,
            Err(e) => return Answer::refused(codes::FAILED, e),
        };
        let Some(approval) = approvals.into_iter().find(|a| a.id == item_id) else {
            return Answer::refused(codes::ITEM_NOT_FOUND, "Nothing waits for that any more");
        };
        if decision == ApprovalDecision::Approved {
            if let Some(why) = self.desktop_only(&approval).await {
                return Answer::refused(
                    codes::DESKTOP_ONLY,
                    format!("Approve this on your computer. {why}."),
                );
            }
        }
        match self
            .inbox
            .decide(item_id.clone(), decision, label(row))
            .await
        {
            Ok(()) => Answer::Decided {
                item_id,
                decision: match decision {
                    ApprovalDecision::Approved => "approved",
                    ApprovalDecision::Rejected => "declined",
                }
                .to_string(),
            },
            Err(e) => Answer::refused(codes::FAILED, e),
        }
    }

    /// `None` when `pin` is the device's; else the refusal to answer
    async fn check_pin(&self, row: &DeviceRow, pin: &str) -> Result<Option<Answer>, String> {
        let stored = row.pin_hash.clone().unwrap_or_default();
        let typed = pin.to_string();
        let right = tokio::task::spawn_blocking(move || pin::matches(&typed, &stored))
            .await
            .map_err(|e| e.to_string())?;
        let id = row.device_id.clone();
        if right {
            self.db
                .call(move |conn| store::right_pin(conn, &id))
                .await?;
            self.sessions.renew(&row.device_id, now_ms());
            return Ok(None);
        }
        self.sessions.end(&row.device_id);
        let now = now_ms();
        let failed = self
            .db
            .call(move |conn| store::wrong_pin(conn, &id, pin::MAX_TRIES, now))
            .await?;
        self.emit(Some(&row.device_id));
        if failed >= pin::MAX_TRIES {
            return Ok(Some(locked()));
        }
        Ok(Some(Answer::Refused {
            code: codes::PIN_WRONG.to_string(),
            message: "That PIN isn't right".to_string(),
            tries_left: Some(pin::MAX_TRIES - failed),
        }))
    }

    /// Hands one relay signal to its handler
    pub async fn on_signal(&self, signal: DeviceSignal) {
        match signal {
            DeviceSignal::Claimed(device) => self.on_claimed(device).await,
            DeviceSignal::Delivered { envelope, .. } => match self.on_envelope(envelope).await {
                Ok(Handled::Dropped(why)) => log::info!("Own devices: dropped an envelope: {why}"),
                Ok(Handled::Answered(_)) => {}
                Err(e) => log::warn!("Own devices: {e}"),
            },
        }
    }
}

fn asks_off() -> Answer {
    Answer::refused(
        codes::ASKS_OFF,
        "Asking from this phone is off. Turn it on on your computer: Settings › Your devices.",
    )
}

fn chat_not_found() -> Answer {
    Answer::refused(
        codes::CHAT_NOT_FOUND,
        "That chat isn't there any more. Start a new one.",
    )
}

fn locked() -> Answer {
    Answer::refused(
        codes::DEVICE_LOCKED,
        "Too many wrong PINs. Unlock this phone on your computer: Settings › Your devices.",
    )
}

fn view(row: &DeviceRow, remote: Option<&OwnDevice>) -> DeviceView {
    let status = match row.state {
        RowState::Pairing => DeviceStatus::Pairing,
        RowState::Claimed => DeviceStatus::Claimed,
        RowState::Active if row.is_locked() => DeviceStatus::Locked,
        RowState::Active => DeviceStatus::Active,
    };
    let seen_here = row.last_seen_at.map(|at| at as f64);
    let seen_there = remote.and_then(|d| d.last_seen_at);
    DeviceView {
        device_id: row.device_id.clone(),
        name: row.name.clone(),
        status,
        fingerprint: row.keys.as_ref().and_then(fingerprint),
        paired_at: row.paired_at.map(|at| at as f64),
        last_seen_at: match (seen_here, seen_there) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        },
        online: remote.is_some_and(|d| d.online),
        failed_pins: row.failed_pins,
        ask_level: row.ask_level,
        trusted: Vec::new(),
    }
}

/// A relay refusal as the screen says it
fn refusal(code: &str, message: &str) -> String {
    match code {
        nandi_protocol::DEVICE_LIMIT => {
            format!("You have as many devices as this relay allows. Revoke one first ({message})")
        }
        nandi_protocol::DEVICE_KEYS_MISMATCH => {
            "The phone's keys changed since it claimed the code. Start the pairing again"
                .to_string()
        }
        _ if message.trim().is_empty() => format!("The relay refused it ({code})"),
        _ => message.to_string(),
    }
}

/// `text` as a QR code, an SVG document
fn qr_svg(text: &str) -> Result<String, String> {
    let code = qrcode::QrCode::new(text.as_bytes())
        .map_err(|e| format!("Couldn't make the QR code: {e}"))?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(240, 240)
        .dark_color(qrcode::render::svg::Color("#000000"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build())
}

/// Hands the relay's own-device news to the service
pub fn watch(state: &AppState, client: &Arc<dyn RelayClient>) {
    let task_state = state.clone();
    let runtime = state.runtime().clone();
    let handler = Box::new(move |signal: DeviceSignal| {
        let state = task_state.clone();
        runtime.spawn(async move {
            match OwnDevices::of(&state) {
                Ok(devices) => devices.on_signal(signal).await,
                Err(e) => log::warn!("Own devices: {e}"),
            }
        });
    });
    let client = client.clone();
    state
        .runtime()
        .spawn(async move { client.on_devices(handler).await });
}
