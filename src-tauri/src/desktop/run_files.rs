//! Opening a file a run touched: desktop-only, as it opens on the host.
//! Finding the file is `rpc::snapshots::resolve_run_file`.

use std::path::Path;

use tauri::State;
use tauri_plugin_opener::OpenerExt;

use crate::services::{snapshots, AppState};

/// The only kinds the OS opens for a file an agent wrote: inert ones.
/// Everything else (scripts, installers, shortcuts, `.html`, `.svg`) is only
/// shown in its folder; pages and SVGs are viewed through the agent pages
/// route instead.
const INERT: &[&str] = &[
    "txt", "csv", "tsv", "json", "md", "log", "png", "jpg", "jpeg", "gif", "webp", "pdf",
];

/// Whether the OS may open `path`: its last extension, any case, is
/// [`INERT`]. A name with a `:` (an NTFS stream), or ending in a dot or a
/// space (Windows drops them, so `a.exe.` is `a.exe`), is never inert.
fn is_inert(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.contains(':') || name.ends_with(['.', ' ']) {
        return false;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| INERT.iter().any(|inert| e.eq_ignore_ascii_case(inert)))
}

/// A path without Windows' extended-length prefix: `canonicalize` returns
/// `\\?\C:\dir\file` (or `\\?\UNC\server\share\file`), which the
/// system's opener doesn't take everywhere
fn plain_path(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    path.strip_prefix(r"\\?\").unwrap_or(path).to_string()
}

/// Opens a file a run touched with its default app, or shows it in the
/// file manager (`reveal`). Anything not [`is_inert`] is only shown in its
/// folder, never opened. `run_file_path` gives the canonical path inside
/// the agent's work folder.
#[tauri::command]
#[specta::specta]
pub async fn open_run_file(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    run_id: String,
    path: String,
    reveal: bool,
) -> Result<(), String> {
    let file = plain_path(
        &snapshots::run_file_path(&state, run_id, path)
            .await?
            .ok_or("That file isn't on this computer anymore")?,
    );
    if reveal || !is_inert(Path::new(&file)) {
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
    fn the_extended_length_prefix_is_taken_off_before_the_opener() {
        assert_eq!(plain_path(r"\\?\C:\runs\a.txt"), r"C:\runs\a.txt");
        assert_eq!(plain_path(r"\\?\UNC\srv\share\a.txt"), r"\\srv\share\a.txt");
        assert_eq!(plain_path(r"C:\runs\a.txt"), r"C:\runs\a.txt");
        assert_eq!(plain_path("/home/me/a.txt"), "/home/me/a.txt");
    }

    #[test]
    fn only_inert_kinds_are_opened() {
        for name in [
            "a.txt", "A.PDF", "x/b.Png", "c.jpeg", "d.csv", "e.json", "f.md",
        ] {
            assert!(is_inert(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn everything_else_is_only_revealed() {
        for name in [
            "a.js",
            "X.JS",
            "a.vbs",
            "a.hta",
            "a.bat",
            "a.cmd",
            "a.lnk",
            "a.url",
            "a.msi",
            "a.scr",
            "a.reg",
            "a.chm",
            "a.appref-ms",
            "a.html",
            "a.svg",
            "a.exe",
            "report.pdf.exe",
            "a.exe.",
            "a.exe ",
            "a.txt:evil.exe",
            "a.exe:x.txt",
            "txt",
            "a.txt.",
            "noext",
            "",
        ] {
            assert!(!is_inert(Path::new(name)), "{name:?}");
        }
    }
}
