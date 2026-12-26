//! How a stdio connector's command starts on a Windows host without
//! `cmd.exe` reading its arguments.
//!
//! `npx`, `npm` and other Node tools are `.cmd` shims. Run through
//! `cmd /C`, an argument holding `&`, `|`, `<`, `>`, `^`, `%VAR%` or `!x!`
//! would start a second command or expand a variable. The arguments come
//! from connector config (a pack's `connector.md`), so they are untrusted.
//!
//! The plan, in order:
//! 1. The command resolves on `PATH` to an `.exe`: start it directly.
//! 2. It resolves to a `.cmd`/`.bat` shim that launches a script or an
//!    `.exe` (npm's shims): start that target directly, `node <script>` for
//!    a script. No shell sees the arguments.
//! 3. A batch file we can't see through: refuse any argument with a
//!    character `cmd.exe` acts on, then let the standard library start it
//!    (it quotes arguments for batch files itself).
//! 4. Not found: start the name as given, so the spawn error says so.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// How many shims deep a shim is followed (yarn's shim calls npm's)
const SHIM_HOPS: usize = 4;

/// Extensions tried, in order, for a bare command name on `PATH`
const PATH_EXTENSIONS: &[&str] = &["exe", "cmd", "bat"];

/// Characters `cmd.exe` acts on inside a batch file's `%*`, quoted or not
/// once expanded, plus line breaks that end its command
const CMD_META: &[char] = &['&', '|', '<', '>', '^', '%', '!', '"', '\r', '\n', '\0'];

/// A program and its argv, started without a shell
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// The launch for `command args` with `path_var` as `PATH`
pub(crate) fn plan(
    command: &str,
    args: &[String],
    path_var: Option<&OsStr>,
) -> Result<Launch, String> {
    let Some(resolved) = resolve(command, path_var) else {
        if is_batch(Path::new(command)) {
            refuse_cmd_meta(command, args)?;
        }
        return Ok(Launch {
            program: PathBuf::from(command),
            args: args.to_vec(),
        });
    };
    if !is_batch(&resolved) {
        return Ok(Launch {
            program: resolved,
            args: args.to_vec(),
        });
    }
    let target = shim_target(&resolved);
    if is_batch(&target) {
        refuse_cmd_meta(command, args)?;
        return Ok(Launch {
            program: target,
            args: args.to_vec(),
        });
    }
    if is_script(&target) {
        let node = node_for(&resolved, path_var);
        let mut argv = vec![target.display().to_string()];
        argv.extend(args.iter().cloned());
        return Ok(Launch {
            program: node,
            args: argv,
        });
    }
    Ok(Launch {
        program: target,
        args: args.to_vec(),
    })
}

/// `Err` naming the first argument `cmd.exe` would act on
fn refuse_cmd_meta(command: &str, args: &[String]) -> Result<(), String> {
    for arg in args {
        if let Some(bad) = arg.chars().find(|c| CMD_META.contains(c)) {
            let shown = bad.escape_default();
            return Err(format!(
                "'{command}' is a batch file, and its argument '{}' holds '{shown}', which \
                 the Windows command shell would act on. Remove it from the connector's \
                 arguments, or point the connector at the program itself",
                arg.escape_default()
            ));
        }
    }
    Ok(())
}

/// The file `command` names: as a path if it has one, else the first match
/// on `PATH` (with `.exe`, `.cmd`, `.bat` tried when it has no extension).
/// The current folder is never searched
fn resolve(command: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let given = Path::new(command);
    let has_extension = given.extension().is_some();
    let candidates = |base: PathBuf| -> Vec<PathBuf> {
        if has_extension {
            vec![base]
        } else {
            PATH_EXTENSIONS
                .iter()
                .map(|ext| base.with_extension(ext))
                .collect()
        }
    };
    let has_dir = given
        .parent()
        .is_some_and(|parent| !parent.as_os_str().is_empty());
    if has_dir {
        return candidates(given.to_path_buf())
            .into_iter()
            .find(|path| path.is_file());
    }
    std::env::split_paths(path_var?)
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| candidates(dir.join(command)))
        .find(|path| path.is_file())
}

fn has_extension_in(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| extensions.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn is_batch(path: &Path) -> bool {
    has_extension_in(path, &["cmd", "bat"])
}

fn is_script(path: &Path) -> bool {
    has_extension_in(path, &["js", "cjs", "mjs"])
}

/// What a shim finally launches, following shims that call shims. A shim
/// we can't see through is returned as it is
fn shim_target(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    for _ in 0..SHIM_HOPS {
        match shim_step(&current) {
            Some(next) => current = next,
            None => break,
        }
    }
    current
}

/// The last script, `.exe` or shim a batch file names in quotes, relative
/// to its own folder (`%~dp0`, `%dp0%`) or absolute, that exists. npm's
/// shims launch their script last (`"%NODE_EXE%" "%NPX_CLI_JS%" %*`, or
/// `"%_prog%" "%dp0%\node_modules\...\cli.js" %*`); earlier ones are
/// helpers such as `npm-prefix.js`
fn shim_step(path: &Path) -> Option<PathBuf> {
    if !is_batch(path) {
        return None;
    }
    let dir = path.parent()?;
    let script = std::fs::read_to_string(path).ok()?;
    script
        .split('"')
        .filter_map(|quoted| {
            // `SET "NAME=%~dp0\..."` names the file after `=`
            let value = quoted.rsplit_once('=').map_or(quoted, |(_, value)| value);
            let launched =
                has_extension_in(Path::new(value), &["exe", "js", "cjs", "mjs", "cmd", "bat"]);
            let name = Path::new(value)
                .file_name()
                .and_then(OsStr::to_str)
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            // Not the interpreter or the shell itself
            if !launched || name == "node.exe" || name == "cmd.exe" {
                return None;
            }
            match value
                .strip_prefix("%dp0%")
                .or_else(|| value.strip_prefix("%~dp0"))
            {
                Some(rest) => Some(
                    rest.split(['\\', '/'])
                        .filter(|part| !part.is_empty())
                        .fold(dir.to_path_buf(), |path, part| path.join(part)),
                ),
                None => Some(PathBuf::from(value)).filter(|target| target.is_absolute()),
            }
        })
        .filter(|target| target.is_file() && target != path)
        .next_back()
}

/// The `node.exe` beside the shim (npm's own layout), else `node` on
/// `PATH`, else the bare name for the spawn to report
fn node_for(shim: &Path, path_var: Option<&OsStr>) -> PathBuf {
    shim.parent()
        .map(|dir| dir.join("node.exe"))
        .filter(|node| node.is_file())
        .or_else(|| resolve("node", path_var).filter(|node| has_extension_in(node, &["exe"])))
        .unwrap_or_else(|| PathBuf::from("node"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    /// Arguments `cmd.exe` would act on, and ordinary ones
    const EVIL: &[&str] = &[
        "& calc",
        "| whoami",
        "%PATH%",
        "!x!",
        "a\"b",
        "^",
        "x > out.txt",
    ];
    const NORMAL: &[&str] = &[
        "-y",
        "@scope/pkg@1.2.3",
        "C:\\Program Files\\My App\\config.json",
    ];

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
    }

    fn path_of(dirs: &[&Path]) -> OsString {
        std::env::join_paths(dirs).unwrap()
    }

    /// Node's own `npx.cmd`: helper script first, the launched one last
    const NODE_NPX: &str = "@ECHO OFF\r\nSETLOCAL\r\n\
        SET \"NODE_EXE=%~dp0\\node.exe\"\r\n\
        SET \"NPM_PREFIX_JS=%~dp0\\node_modules\\npm\\bin\\npm-prefix.js\"\r\n\
        SET \"NPX_CLI_JS=%~dp0\\node_modules\\npm\\bin\\npx-cli.js\"\r\n\
        \"%NODE_EXE%\" \"%NPX_CLI_JS%\" %*\r\n";

    /// A global package's shim written by npm's cmd-shim
    const CMD_SHIM: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n\
        :start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\
        IF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n)\r\n\
        endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\mcp-thing\\bin\\cli.js\" %*\r\n";

    #[test]
    fn npx_runs_as_node_and_its_script_so_no_shell_reads_the_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let node_dir = dir.path().join("nodejs");
        std::fs::create_dir_all(&node_dir).unwrap();
        std::fs::write(node_dir.join("npx.cmd"), NODE_NPX).unwrap();
        touch(&node_dir.join("node.exe"));
        touch(&node_dir.join("node_modules/npm/bin/npm-prefix.js"));
        let cli = node_dir
            .join("node_modules")
            .join("npm")
            .join("bin")
            .join("npx-cli.js");
        touch(&cli);
        let path = path_of(&[node_dir.as_path()]);

        let mut args = strings(NORMAL);
        args.extend(strings(EVIL));
        let launch = plan("npx", &args, Some(&path)).unwrap();

        assert_eq!(launch.program, node_dir.join("node.exe"));
        // Each argument reaches node as its own argv entry, unchanged:
        // `& calc` is text, never a second command
        let mut expected = vec![cli.display().to_string()];
        expected.extend(args.iter().cloned());
        assert_eq!(launch.args, expected);
        assert!(!launch.args.iter().any(|a| a == "/C"));
    }

    #[test]
    fn a_cmd_shim_finds_node_on_path_when_it_has_none_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("npm-global");
        let node_dir = dir.path().join("nodejs");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("mcp-thing.cmd"), CMD_SHIM).unwrap();
        let cli = bin
            .join("node_modules")
            .join("mcp-thing")
            .join("bin")
            .join("cli.js");
        touch(&cli);
        touch(&node_dir.join("node.exe"));
        let path = path_of(&[bin.as_path(), node_dir.as_path()]);

        let args = strings(&["| whoami", "%PATH%"]);
        let launch = plan("mcp-thing", &args, Some(&path)).unwrap();
        assert_eq!(launch.program, node_dir.join("node.exe"));
        assert_eq!(
            launch.args,
            vec![
                cli.display().to_string(),
                "| whoami".into(),
                "%PATH%".into()
            ]
        );
    }

    #[test]
    fn an_opaque_batch_file_refuses_every_shell_metacharacter() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("tool.cmd");
        std::fs::write(&shim, "@echo off\r\nsomething-else %*\r\n").unwrap();
        let path = path_of(&[dir.path()]);

        for evil in EVIL {
            let error = plan("tool", &strings(&["ok", evil]), Some(&path)).unwrap_err();
            assert!(error.contains("batch file"), "{evil}: {error}");
        }
        // Ordinary arguments, a path with spaces among them, still start it
        let launch = plan("tool", &strings(NORMAL), Some(&path)).unwrap();
        assert_eq!(launch.program, shim);
        assert_eq!(launch.args, strings(NORMAL));
    }

    #[test]
    fn a_batch_file_given_by_path_is_checked_too() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("run.bat");
        std::fs::write(&shim, "@echo off\r\n%*\r\n").unwrap();
        let command = shim.display().to_string();
        assert!(plan(&command, &strings(&["& calc"]), None).is_err());
        // Not on disk at all: still never handed to a shell unchecked
        assert!(plan("missing.cmd", &strings(&["!x!"]), None).is_err());
    }

    #[test]
    fn an_exe_starts_directly_with_its_arguments_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let uvx = dir.path().join("uvx.exe");
        touch(&uvx);
        let path = path_of(&[dir.path()]);
        let args = strings(&["mcp-server@1.2.3", "& calc"]);
        let launch = plan("uvx", &args, Some(&path)).unwrap();
        assert_eq!(launch, Launch { program: uvx, args });
    }

    #[test]
    fn an_unknown_command_is_started_by_name_so_the_spawn_reports_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = path_of(&[dir.path()]);
        let args = strings(&["& calc"]);
        let launch = plan("no-such-tool", &args, Some(&path)).unwrap();
        assert_eq!(
            launch,
            Launch {
                program: PathBuf::from("no-such-tool"),
                args
            }
        );
    }

    #[test]
    fn a_shim_never_resolves_to_the_shell_itself() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("wrap.cmd");
        let cmd_exe = dir.path().join("cmd.exe");
        touch(&cmd_exe);
        std::fs::write(
            &shim,
            format!("@\"{}\" /c something %*\r\n", cmd_exe.display()),
        )
        .unwrap();
        let path = path_of(&[dir.path()]);
        assert!(plan("wrap", &strings(&["& calc"]), Some(&path)).is_err());
    }
}
