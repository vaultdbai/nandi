//! The desktop app's own Tauri side: the commands `rpc::commands!` can't
//! declare, and the event sink to the webview.
//!
//! Every other command is one line in `rpc/` and works on both transports.
//! A command belongs here only when it needs what a browser doesn't have:
//!
//! | Module          | Why it isn't RPC                                                   |
//! | --------------- | ------------------------------------------------------------------ |
//! | `aws_login_helper` | Saving approves a host program through a native dialog; main window only |
//! | `attachments`   | `pick_attachments` opens the native file picker on this computer   |
//! | `companion`     | Shows, places and pins the companion window; the global hotkey     |
//! | `events`        | Not a command: emits core events to the webview (`TauriSink`)      |
//! | `lock_box`       | `reveal_lock_box_entry` returns a plain value: only to this computer's window, never over HTTP |
//! | `machine`       | `get_computer_ready` starts installers that raise an OS admin prompt; only from the desktop window |
//! | `notifications` | `send_native_notification` shows an OS notification                |
//! | `profiles`      | `open_profile` starts another Nandi process; the list is on this computer |
//! | `recovery`      | Typed errors (`RecoveryError`); the browser has `http/recovery.rs` |
//! | `run_files`     | `open_run_file` opens a run's file with its app on this computer   |
//!
//! The web client answers these itself (`DesktopCommands` in
//! `src/lib/client/types.ts`), mostly with "use the desktop app".

pub mod attachments;
pub mod aws_login_helper;
pub mod companion;
pub mod events;
pub mod lock_box;
pub mod machine;
pub mod notifications;
pub mod profiles;
pub mod recovery;
pub mod run_files;

/// Every command in this module, by name. `rpc/mod.rs` tests that each
/// generated command is RPC or one of these, so none is left off both.
#[cfg(test)]
pub const COMMANDS: &[&str] = &[
    "pick_attachments",
    "toggle_companion_window",
    "quit_nandi",
    "place_companion",
    "set_companion_bubble",
    "set_companion_pinned",
    "companion_focus_request",
    "send_native_notification",
    "save_emergency_data",
    "load_emergency_data",
    "cleanup_old_recovery_files",
    "open_run_file",
    "reveal_lock_box_entry",
    "get_computer_ready",
    "list_profiles",
    "create_profile",
    "rename_profile",
    "remove_profile",
    "open_profile",
    "get_aws_login_helper",
    "save_aws_login_helper",
    "renew_aws_login_helper",
];
