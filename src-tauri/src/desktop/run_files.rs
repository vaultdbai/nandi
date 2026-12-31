//! Opening a file a run touched: desktop-only, as it opens on the host.
//! Finding the file is `rpc::snapshots::resolve_run_file`.

use std::path::Path;

use tauri::State;
use tauri_plugin_opener::OpenerExt;

use crate::services::{snapshots, AppState};

/// Files a browser runs as a web page: scripts and network requests with no
/// CSP and no egress proxy. An agent writes them, so Nandi never hands them
/// to the OS (the system browser); it only shows where they are.
/// Agent pages (`agent_pages`) are how they are viewed.
fn is_active_document(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            ["html", "htm", "xhtml", "mhtml", "svg"]
                .iter()
                .any(|active| e.eq_ignore_ascii_case(active))
        })
}

/// Opens a file a run touched with its default app, or shows it in the
/// file manager (`reveal`). A web page or SVG is only ever shown in its
/// folder, never opened ([`is_active_document`]).
#[tauri::command]
#[specta::specta]
pub async fn open_run_file(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    run_id: String,
    path: String,
    reveal: bool,
) -> Result<(), String> {
    let file = snapshots::run_file_path(&state, run_id, path)
        .await?
        .ok_or("That file isn't on this computer anymore")?;
    if reveal || is_active_document(&file) {
        app.opener().reveal_item_in_dir(&file)
    } else {
        app.opener().open_path(file, None::<&str>)
    }
    .map_err(|e| format!("Couldn't open the file: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_pages_and_svgs_are_never_opened() {
        for name in ["a.html", "A.HTM", "b.svg", "c.xhtml", "d.mhtml", "x/y.Html"] {
            assert!(is_active_document(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn other_files_open_as_before() {
        for name in ["a.txt", "b.png", "c.pdf", "html", "d.html.txt", "e.svgz", "f"] {
            assert!(!is_active_document(Path::new(name)), "{name}");
        }
    }
}
