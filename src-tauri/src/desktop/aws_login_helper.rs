//! The AWS login helper's commands: desktop-only, and only from the main
//! window. Saving approves a program that runs on this computer, so the
//! approval is a native dialog shown from here, naming the resolved program
//! and its arguments; a webview alone can't approve one. The companion
//! window and browsers never reach these.

use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::sync::oneshot;

use crate::services::domain::login_helper::LoginHelper;
use crate::services::harness::login_helper::{self, LoginHelperRun, LoginHelperSettings, Prepared};
use crate::services::AppState;

/// The window that may set up and run the login helper
pub const MAIN_WINDOW: &str = "main";

/// Refuses every window but the main one
pub fn main_window_only(label: &str) -> Result<(), String> {
    if label == MAIN_WINDOW {
        Ok(())
    } else {
        Err("The AWS login helper can only be set up from Nandi's main window.".to_string())
    }
}

/// The login helper, whether it is approved, and its last run
#[tauri::command]
#[specta::specta]
pub async fn get_aws_login_helper(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<LoginHelperSettings, String> {
    main_window_only(window.label())?;
    login_helper::settings(&state).await
}

/// Saves the login helper once the person approves it in a native dialog
/// (`None` removes it, no dialog)
#[tauri::command]
#[specta::specta]
pub async fn save_aws_login_helper(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    helper: Option<LoginHelper>,
) -> Result<LoginHelperSettings, String> {
    main_window_only(window.label())?;
    let prepared = match helper {
        None => None,
        Some(helper) => {
            let prepared = login_helper::prepare(helper, login_helper::host_env())?;
            if !confirm(&app, &window, &prepared).await {
                return Err(
                    "You didn't approve the login helper, so nothing was saved.".to_string()
                );
            }
            Some(prepared)
        }
    };
    login_helper::save(&state, prepared).await
}

/// Renew: runs the approved login helper on this computer, then whoami
#[tauri::command]
#[specta::specta]
pub async fn renew_aws_login_helper(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<LoginHelperRun, String> {
    main_window_only(window.label())?;
    login_helper::renew(&state).await
}

/// The native approval: what will run, on this computer, as the person
async fn confirm(app: &AppHandle, window: &WebviewWindow, prepared: &Prepared) -> bool {
    let (tx, rx) = oneshot::channel();
    app.dialog()
        .message(login_helper::approval_text(prepared))
        .title("Approve the AWS login helper")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Approve".to_string(),
            "Cancel".to_string(),
        ))
        .parent(window)
        .show(move |approved| {
            let _ = tx.send(approved);
        });
    rx.await.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_main_window_may_use_the_login_helper() {
        assert!(main_window_only("main").is_ok());
        for label in ["companion", "Main", "", "main2"] {
            assert!(main_window_only(label).is_err(), "{label}");
        }
    }
}
