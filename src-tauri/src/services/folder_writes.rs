//! Writes into a shared folder the agent may only read (owner, 2027-01-01).
//!
//! Approvals follow what crosses the sandbox boundary. A folder shared into
//! an agent's container is mounted read-only unless the person gave write,
//! so a write there is one of the things that still asks. When the agent
//! calls `write_file` on `/agent/folders/<id>/…` and that folder is
//! read-only for it, the run pauses on an access card (`services::access`,
//! family `folder`):
//!
//! | Answer                 | What happens                                           |
//! | ---------------------- | ------------------------------------------------------ |
//! | Allow once             | This run may write there; each write is on the host    |
//! | Always for this folder | The same, plus a saved grant (agent + folder): the     |
//! |                        | folder mounts read-write from the next container       |
//! | Don't allow            | The call fails; not asked again in this run            |
//!
//! The grant is an ordinary connector grant on `folder__<id>`
//! ([`grant_id`]), so Settings › Connector access lists it with the others
//! and Remove takes it back. A policy that keeps the folder read-only wins
//! (no card: the call is refused), and a folder holding Nandi's own files is
//! never writable. `shell` can't write a read-only mount: only `write_file`
//! asks. A folder the person shared writable needs no card: the container
//! writes it.

use serde_json::Value;

use crate::runtime::FOLDERS_MOUNT;
use crate::services::connectors::folders::{self, Access, SharedFolder};
use crate::services::domain::grant::{GrantAccess, Grants};

/// What a folder grant's connector ID starts with
pub const GRANT_PREFIX: &str = "folder__";

/// The container tool whose writes into a shared folder are gated
pub const WRITE_TOOL: &str = "write_file";

/// The connector ID of the grant that lets an agent write `folder`
pub fn grant_id(folder: &str) -> String {
    format!("{GRANT_PREFIX}{folder}")
}

/// The folder a grant's connector ID is for, when it is a folder grant
pub fn folder_of_grant(id: &str) -> Option<&str> {
    id.strip_prefix(GRANT_PREFIX)
        .filter(|folder| folders::valid_id(folder))
}

/// Whether the connectors an access check allowed mean a folder write
/// done on the host
pub fn on_host(allowed: &[String]) -> bool {
    allowed.iter().any(|id| folder_of_grant(id).is_some())
}

/// The shared folder a call writes into, and the path inside it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub folder: String,
    pub relative: String,
}

/// The folder `write_file` writes into when its path is
/// `/agent/folders/<id>/<file>`. `None` for any other tool or path, and for
/// a path with `.` or `..` in it (the container resolves those). Pure.
pub fn target(tool: &str, args: &Value) -> Option<Target> {
    if tool != WRITE_TOOL {
        return None;
    }
    let path = args.get("path")?.as_str()?.trim();
    let rest = path.strip_prefix(FOLDERS_MOUNT)?.strip_prefix('/')?;
    let (folder, relative) = rest.split_once('/')?;
    let relative = relative.trim_end_matches('/');
    let plain = relative
        .split('/')
        .all(|part| !part.is_empty() && part != "." && part != ".." && !part.contains('\\'));
    (folders::valid_id(folder) && plain).then(|| Target {
        folder: folder.to_string(),
        relative: relative.to_string(),
    })
}

/// `folders` with each one `agent` holds a write grant on made writable.
/// Policies narrow the result afterwards, so one that keeps a folder
/// read-only still wins. Pure.
pub fn widen(folders: Vec<SharedFolder>, grants: &Grants, agent: &str) -> Vec<SharedFolder> {
    folders
        .into_iter()
        .map(|folder| {
            let granted = grants.allows(agent, &grant_id(&folder.id), GrantAccess::Write);
            let access = if granted {
                Access::Write
            } else {
                folder.access
            };
            SharedFolder { access, ..folder }
        })
        .collect()
}

/// What the person decided about this folder earlier in the run
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Earlier {
    /// Allowed once, or always, in this run
    pub allowed: bool,
    /// Not allowed, or the card expired
    pub refused: bool,
}

/// What a write into a shared folder gets
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// Nothing to decide: the container writes it
    NotGated,
    /// Allowed: written on the host, since the container's mount may be
    /// read-only (made before the yes)
    OnHost,
    /// Ask the person: Allow once, Always for this folder, Don't allow
    Ask,
    /// Refused; the model reads why
    Refused(String),
}

/// Decides a write into a folder the agent has at `access` (after the
/// policies). A writable folder is the container's to write, a grant from
/// an earlier run included: its container mounts it read-write. The host
/// writes only for a yes given in this run, whose container may still have
/// it read-only. The two checks are read only when they matter. Pure over
/// its inputs.
pub fn gate(
    access: Access,
    earlier: Earlier,
    policy_admits: impl FnOnce() -> bool,
    holds_nandi_files: impl FnOnce() -> bool,
) -> Gate {
    if access == Access::Write && !earlier.allowed {
        return Gate::NotGated;
    }
    if !policy_admits() {
        return Gate::Refused("a policy keeps this folder read-only for this agent".into());
    }
    if holds_nandi_files() {
        return Gate::Refused(folders::NANDI_OWN_WHY.into());
    }
    if earlier.allowed {
        return Gate::OnHost;
    }
    if earlier.refused {
        return Gate::Refused(
            "the person didn't allow it in this task. Don't try again; say what you would have \
             written"
                .into(),
        );
    }
    Gate::Ask
}

/// Whether writing `folder` would reach Nandi's own files (the gold copy,
/// the databases, the keys' folder)
pub fn holds_nandi_files(folder: &SharedFolder) -> bool {
    let path = crate::services::connectors::expand_home(&folder.path);
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    folders::writes_into_nandi(&path, Access::Write, folders::own_dir().as_deref())
}

/// Writes the file a `write_file` call names, on the host, into one of
/// `folders` (the agent's). Only after the access check allowed it.
pub fn write_on_host(folders: &[SharedFolder], args: &Value) -> Result<Value, String> {
    let target = target(WRITE_TOOL, args).ok_or("This isn't a write into a shared folder")?;
    let folder = folders
        .iter()
        .find(|f| f.id == target.folder)
        .ok_or_else(|| format!("'{}' isn't shared with you", target.folder))?;
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .ok_or("Missing string argument 'content'")?;
    crate::services::connectors::write_allowed(folder, &target.relative, content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::domain::grant::ConnectorGrant;
    use serde_json::json;

    fn folder(id: &str, access: Access) -> SharedFolder {
        SharedFolder {
            id: id.into(),
            path: format!("/data/{id}"),
            access,
        }
    }

    #[test]
    fn only_write_file_into_a_shared_folder_is_a_target() {
        let write = |path: &str| target(WRITE_TOOL, &json!({"path": path, "content": "x"}));
        assert_eq!(
            write("/agent/folders/docs/notes/plan.md"),
            Some(Target {
                folder: "docs".into(),
                relative: "notes/plan.md".into()
            })
        );
        for path in [
            "report.md",
            "/agent/workdir/report.md",
            "/agent/folders/docs",
            "/agent/folders/docs/",
            "/agent/folders/docs/../skill/agent.md",
            "/agent/folders/docs/./a.md",
            "/agent/folders/Bad Name/a.md",
            "/agent/foldersx/docs/a.md",
        ] {
            assert_eq!(write(path), None, "{path}");
        }
        let read = json!({"path": "/agent/folders/docs/a.md"});
        assert_eq!(target("read_file", &read), None);
        assert_eq!(
            target("shell", &json!({"cmd": "rm -rf /agent/folders/docs"})),
            None
        );
    }

    #[test]
    fn grant_ids_name_the_folder() {
        assert_eq!(grant_id("reports"), "folder__reports");
        assert_eq!(folder_of_grant("folder__reports"), Some("reports"));
        assert_eq!(folder_of_grant("outlook"), None);
        assert_eq!(folder_of_grant("folder__"), None);
        assert!(on_host(&["folder__reports".into()]));
        assert!(!on_host(&["outlook".into()]));
    }

    #[test]
    fn a_write_grant_widens_only_its_agent_and_folder() {
        let grants = Grants::new(vec![
            ConnectorGrant::new("writer", &grant_id("docs"), GrantAccess::Write).unwrap(),
            ConnectorGrant::new("writer", &grant_id("photos"), GrantAccess::Read).unwrap(),
        ])
        .unwrap();
        let list = || {
            vec![
                folder("docs", Access::Read),
                folder("photos", Access::Read),
                folder("out", Access::Write),
            ]
        };
        let widened = widen(list(), &grants, "writer");
        let access: Vec<Access> = widened.iter().map(|f| f.access).collect();
        assert_eq!(access, [Access::Write, Access::Read, Access::Write]);
        let other = widen(list(), &grants, "reviewer");
        assert_eq!(other, list(), "another agent's grant changes nothing");
    }

    #[test]
    fn a_read_only_folder_asks_and_the_answer_holds_for_the_run() {
        let (read, write) = (Access::Read, Access::Write);
        let allowed = Earlier {
            allowed: true,
            refused: false,
        };
        let refused = Earlier {
            allowed: false,
            refused: true,
        };
        let yes = || true;
        let no = || false;
        let policy = Gate::Refused("a policy keeps this folder read-only for this agent".into());
        let own = Gate::Refused(folders::NANDI_OWN_WHY.into());
        // (case, access, earlier, policy admits, Nandi's files, gate)
        let none = Earlier::default();
        let cases: Vec<(&str, Access, Earlier, bool, bool, Gate)> = vec![
            ("read-only: asks", read, none, true, false, Gate::Ask),
            (
                "allowed in this run",
                read,
                allowed,
                true,
                false,
                Gate::OnHost,
            ),
            ("shared writable", write, none, false, true, Gate::NotGated),
            // A grant from an earlier run: the container mounts it writable
            (
                "always, before this run",
                write,
                none,
                true,
                false,
                Gate::NotGated,
            ),
            (
                "always, in this run",
                write,
                allowed,
                true,
                false,
                Gate::OnHost,
            ),
            ("a policy wins", read, none, false, false, policy.clone()),
            (
                "a policy wins over once",
                read,
                allowed,
                false,
                false,
                policy.clone(),
            ),
            (
                "a policy wins over always",
                write,
                allowed,
                false,
                false,
                policy,
            ),
            ("never Nandi's own files", read, none, true, true, own),
        ];
        for (case, access, earlier, admits, nandi, expected) in cases {
            let got = gate(access, earlier, || admits, || nandi);
            assert_eq!(got, expected, "{case}");
        }
        assert!(matches!(
            gate(read, refused, yes, no),
            Gate::Refused(why) if why.contains("didn't allow")
        ));
    }

    #[test]
    fn an_allowed_write_lands_on_the_host_inside_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = SharedFolder {
            id: "docs".into(),
            path: tmp.path().display().to_string(),
            access: Access::Read,
        };
        let args = json!({"path": "/agent/folders/docs/out/plan.md", "content": "done"});
        write_on_host(std::slice::from_ref(&shared), &args).unwrap();
        let written = std::fs::read_to_string(tmp.path().join("out").join("plan.md")).unwrap();
        assert_eq!(written, "done");
        let elsewhere = json!({"path": "/agent/folders/other/a.md", "content": "x"});
        assert!(write_on_host(std::slice::from_ref(&shared), &elsewhere).is_err());
    }
}
