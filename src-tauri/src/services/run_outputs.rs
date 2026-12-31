//! A run's own files: `runs/<run_id>/` in the agent's work folder
//! (`/agent/workdir/runs/<run_id>/` in the container).
//!
//! Files an agent makes for one run or chat belong there, not in the
//! person's notes; lasting things stay in `my-notes`. The run's Files tab
//! lists the folder and chat links `nandi://run/<run_id>/files/<name>` open
//! its files. A web page or SVG opens through the agent pages route
//! (`agent_pages`, strict CSP) in the agent's own browser, never the
//! system browser.

use std::path::{Path, PathBuf};

use serde::Serialize;
use specta::Type;

use crate::services::{agent_pages, AppState};

/// The folder in the agent's work folder
pub const FOLDER: &str = "runs";
/// The pages-route prefix of a run's folder (`pages/runs/` stays a page folder)
pub const URL_PREFIX: &str = "_runs/";
const MAX_FILES: usize = 200;
const MAX_DEPTH: usize = 3;

/// What the agent is told about its run's folder
pub fn prompt(run_id: &str) -> String {
    format!(
        "\n\nThis run's id is {run_id}. Save this run's outputs in /agent/workdir/{FOLDER}/{run_id}/ and link them in your reply as nandi://run/{run_id}/files/<name>; use my-notes only for lasting notes."
    )
}

/// One file of a run's folder
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RunOutputFile {
    /// Path inside the run's folder, `/`-separated
    pub name: String,
    pub size: f64,
    /// A web page or SVG: opens in the agent's browser through the pages
    /// route with the strict policy (never with the OS)
    pub page: bool,
}

/// A run's folder and the agent it belongs to
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RunOutputs {
    pub agent_id: String,
    pub files: Vec<RunOutputFile>,
}

/// A run ID is a plain name: it becomes a folder name
fn valid_run_id(run_id: &str) -> bool {
    !run_id.is_empty()
        && run_id.len() <= 64
        && run_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `<workdir>/runs/<run_id>`
pub fn dir_in(workdir: &Path, run_id: &str) -> Option<PathBuf> {
    valid_run_id(run_id).then(|| workdir.join(FOLDER).join(run_id))
}

/// Creates the run's folder (at run start), so the agent can write into it
pub async fn ensure(agent_id: &str, run_id: &str) {
    let Ok(work) = crate::utils::nandi_config::work_dir() else {
        return;
    };
    if let Some(dir) = dir_in(&work.join(agent_id), run_id) {
        let _ = tokio::fs::create_dir_all(dir).await;
    }
}

/// Whether a file is shown as a page (never opened by the OS)
pub fn is_page(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            ["html", "htm", "svg"]
                .iter()
                .any(|page| e.eq_ignore_ascii_case(page))
        })
}

/// The files under `dir`, plain files only: a symlink is skipped, and so is
/// anything whose real path leaves `dir`
pub fn list_in(dir: &Path) -> Vec<RunOutputFile> {
    let Ok(root) = dir.canonicalize() else {
        return Vec::new();
    };
    let mut files = Vec::new();
    walk(&root, &root, 0, &mut files);
    files.sort_by(|a, b| a.name.cmp(&b.name));
    files
}

fn walk(root: &Path, dir: &Path, depth: usize, files: &mut Vec<RunOutputFile>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if files.len() >= MAX_FILES {
            return;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() && depth < MAX_DEPTH {
            walk(root, &path, depth + 1, files);
        } else if kind.is_file() {
            let Ok(real) = path.canonicalize() else {
                continue;
            };
            let Ok(rel) = real.strip_prefix(root) else {
                continue;
            };
            let name = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let size = entry.metadata().map_or(0, |m| m.len());
            files.push(RunOutputFile {
                page: is_page(&name),
                name,
                size: size as f64,
            });
        }
    }
}

/// The run's files and its agent
/// when the run is `agent_id`'s: a link naming another agent's run is not found
pub async fn list(
    state: &AppState,
    run_id: String,
    agent_id: String,
) -> Result<RunOutputs, String> {
    let id = run_id.clone();
    let run = state
        .db()
        .call(move |conn| crate::db::get_run(conn, &id))
        .await?
        .filter(|run| run.agent_id == agent_id)
        .ok_or_else(|| format!("Run {run_id} not found"))?;
    let work = crate::utils::nandi_config::work_dir()?.join(&run.agent_id);
    let files = dir_in(&work, &run_id)
        .map(|dir| list_in(&dir))
        .unwrap_or_default();
    Ok(RunOutputs {
        agent_id: run.agent_id,
        files,
    })
}

/// The pages-route address of a run's web page, `None` for a name that
/// isn't a page
pub fn page_url(agent_id: &str, run_id: &str, name: &str) -> Option<String> {
    (valid_run_id(run_id) && is_page(name))
        .then(|| agent_pages::url(agent_id, &format!("{URL_PREFIX}{run_id}/{name}")))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_id_is_a_plain_folder_name() {
        assert!(dir_in(Path::new("/w"), "0b9c-2f1e_5d").is_some());
        for bad in ["", "..", "a/b", "a\\b", "../x", "a b", "a.b"] {
            assert!(dir_in(Path::new("/w"), bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn pages_are_html_and_svg() {
        assert!(is_page("a.HTML") && is_page("x/b.svg") && is_page("c.htm"));
        assert!(!is_page("a.png") && !is_page("html") && !is_page("a.html.txt"));
    }

    #[test]
    fn lists_files_with_names_inside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("report.html"), "<p/>").unwrap();
        std::fs::create_dir(dir.path().join("data")).unwrap();
        std::fs::write(dir.path().join("data").join("a.csv"), "1,2").unwrap();
        let files = list_in(dir.path());
        let names: Vec<_> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["data/a.csv", "report.html"]);
        assert!(files[1].page && !files[0].page);
        assert_eq!(files[0].size, 3.0);
        assert!(list_in(&dir.path().join("missing")).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_folder_is_not_listed() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "x").unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), dir.path().join("l.txt"))
            .unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("d")).unwrap();
        assert!(list_in(dir.path()).is_empty());
    }

    #[test]
    fn the_prompt_names_the_folder_and_the_link() {
        let text = prompt("r1");
        assert!(text.contains("/agent/workdir/runs/r1/"));
        assert!(text.contains("nandi://run/r1/files/<name>"));
        assert!(text.contains("my-notes"));
    }
}
