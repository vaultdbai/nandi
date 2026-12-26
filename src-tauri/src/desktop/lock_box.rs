//! Showing a Lock box value: desktop-only. The plain value is returned only
//! to the desktop window, never over `POST /api/rpc` to a browser or a
//! phone. Everything else about the Lock box is `rpc::lock_box`.

use tauri::State;

use crate::services::lock_box::entries::{self, RevealedEntry};
use crate::services::AppState;

/// Shows an entry's value and notes to the person at this computer, with
/// the box unlocked; on the record
#[tauri::command]
#[specta::specta]
pub async fn reveal_lock_box_entry(
    state: State<'_, AppState>,
    id: String,
) -> Result<RevealedEntry, String> {
    entries::reveal_entry(&state, id, None).await
}
