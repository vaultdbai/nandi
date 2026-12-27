//! Lock box commands (`services::lock_box`): Settings › Lock box. An
//! entry's value comes in once, with `add_lock_box_entry` (or from a CSV of
//! passwords), and never goes back out. `reveal_lock_box_entry` is
//! desktop-only (`desktop/lock_box.rs`), so no plain value crosses HTTP.

use crate::services::lock_box::entries::{self, EntryChange, ImportDone, ImportPreview, NewEntry};
use crate::services::lock_box::vault::{self, SetupPhrase, VaultStatus};
use crate::services::lock_box::{self, LockBoxOverview};

super::commands! {
    /// Every entry and the OS unlock this computer has. Never a value.
    fn get_lock_box(state) -> LockBoxOverview => lock_box::overview(&state).await;

    /// Adds an entry (a login, API key, token, SSH key or note): its value straight into the OS keychain; returns its ID
    fn add_lock_box_entry(state, entry: NewEntry) -> String => entries::add_entry(&state, entry).await;

    /// Changes an entry's fields and rules; a secret left out stays as it is
    fn update_lock_box_entry(state, change: EntryChange) -> () => entries::update_entry(&state, change).await;

    /// Removes an entry and its keychain entry
    fn delete_lock_box_entry(state, id: String) -> () => entries::delete_entry(&state, id).await;

    /// Unlocks a Locked key through the OS prompt; returns when it locks again (epoch ms)
    fn unlock_lock_box_key(state, name: String) -> f64 => lock_box::unlock_now(&state, name).await;

    /// Locks a key again now
    fn lock_lock_box_key(state, name: String) -> () => lock_box::lock_now(&state, name).await;

    /// Setting up the box's password, step 1: returns the recovery phrase (shown once) and the places of 3 words to ask back
    fn start_lock_box_setup(state, password: String) -> SetupPhrase => vault::start_setup(&state, password).await;

    /// Setting up, step 2: the 3 words back. Seals every key in place and unlocks the box
    fn finish_lock_box_setup(state, words: Vec<String>) -> VaultStatus => vault::finish_setup(&state, words).await;

    /// Setting up in managed mode with no recovery phrase (when org policy sets `secrets.lock_box_phrase: optional`)
    fn setup_lock_box_without_phrase(state, password: String) -> VaultStatus => vault::setup_without_phrase(&state, password).await;

    /// Unlocks the box with its password for its unlock time; returns when it locks again (epoch ms)
    fn unlock_lock_box(state, password: String) -> f64 => vault::unlock(&state, password).await;

    /// Locks the box now
    fn lock_lock_box(state) -> () => { vault::lock(&state); Ok(()) };

    /// A forgotten password: the recovery phrase sets a new one and unlocks the box
    fn recover_lock_box(state, phrase: String, password: String) -> f64 => vault::recover(&state, phrase, password).await;

    /// Deletes every entry in the box, and its password; `confirm` is `RESET`
    fn reset_lock_box(state, confirm: String) -> () => vault::reset(&state, confirm).await;

    /// How long an unlock lasts (1 to 240 minutes)
    fn set_lock_box_unlock_minutes(state, minutes: u32) -> () => vault::set_unlock_minutes(&state, minutes).await;

    /// What importing the passwords CSV at `path` would do: sites and usernames, never a password
    fn preview_password_import(state, path: String) -> ImportPreview => entries::preview_import(&state, path).await;

    /// Imports the passwords CSV at `path`; saved ones get the file's password only with `update_saved`
    fn import_passwords(state, path: String, update_saved: bool) -> ImportDone => entries::import(&state, path, update_saved).await;

    /// Deletes the CSV imported last (it holds every password in plain text)
    fn delete_imported_password_file(state) -> () => entries::delete_imported_file(&state).await;

    /// "Always allow <agent> to sign in to <site>": its fills no longer ask (the sign-in card's second button)
    fn allow_lock_box_sign_in(state, agent_id: String, site: String) -> () => lock_box::sign_in::allow(&state, agent_id, site).await;

    /// Removes an "Always allow": the agent's next fill on the site asks again
    fn remove_lock_box_sign_in(state, agent_id: String, site: String) -> () => lock_box::sign_in::remove(&state, agent_id, site).await;
}
