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
//! 2. It resolves to a `.cmd`/`.bat` shim whose launching line is exactly
//!    `"<program>" %*` or `"<node>" "<script.js>" %*` (npm's shims): start
//!    that program, or `node <script>`, directly. No shell sees the
//!    arguments. A shim that adds arguments of its own (`powershell -File`,
//!    `python script.py`) is never seen through: dropping them would hand
//!    the connector's arguments to an interpreter.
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

/// Programs a shim is never resolved to on its own: given the connector's
/// arguments directly, their first argument can be code (`-c`, `-e`,
/// `-Command`, a script)
const INTERPRETERS: &[&str] = &[
    "powershell",
    "pwsh",
    "cscript",
    "wscript",
    "mshta",
    "python",
    "python3",
    "pythonw",
    "py",
    "pyw",
    "rundll32",
    "regsvr32",
    "cmd",
    "bash",
    "sh",
    "wsl",
    "node",
    "deno",
    "bun",
    "ruby",
    "perl",
    "php",
    "java",
    "javaw",
    "msiexec",
];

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
    let launch = |program: PathBuf, args: Vec<String>| Launch { program, args };
    let Some(resolved) = resolve(command, path_var) else {
        if is_batch(Path::new(command)) {
            refuse_cmd_meta(command, args)?;
        }
        return Ok(launch(PathBuf::from(command), args.to_vec()));
    };
    if !is_batch(&resolved) {
        return Ok(launch(resolved, args.to_vec()));
    }
    match see_through(&resolved) {
        Some(Step::Program(program)) => Ok(launch(program, args.to_vec())),
        Some(Step::Node { dir, script }) => {
            let mut argv = vec![script.display().to_string()];
            argv.extend(args.iter().cloned());
            Ok(launch(node_for(&dir, path_var), argv))
        }
        None => {
            refuse_cmd_meta(command, args)?;
            Ok(launch(resolved, args.to_vec()))
        }
    }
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

/// An interpreter or shell, by file stem (`python3.exe` is `python3`)
fn is_interpreter(path: &Path) -> bool {
    path.file_stem()
        .and_then(OsStr::to_str)
        .is_some_and(|stem| INTERPRETERS.iter().any(|i| stem.eq_ignore_ascii_case(i)))
}

/// What a shim hands its arguments to, unchanged
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// `"<program>" %*`: an `.exe` (never an interpreter) or another shim
    Program(PathBuf),
    /// `"<node>" "<script>" %*`, from the shim in `dir`
    Node { dir: PathBuf, script: PathBuf },
}

/// The program or Node script a shim finally launches, following shims
/// that call shims. `None` for a shim we can't see through
fn see_through(shim: &Path) -> Option<Step> {
    let mut current = shim.to_path_buf();
    for _ in 0..SHIM_HOPS {
        match shim_step(&current)? {
            Step::Program(next) if is_batch(&next) => current = next,
            step => return Some(step),
        }
    }
    None
}

// TODO: harness/claude_sdk.rs `shim_target` reads npm shims for Claude
// Code with its own looser rules; move it onto `see_through` when that
// file is next touched.

/// One shim's launch, if its launching line passes `%*` on unchanged to
/// exactly one program, or to node and one script. Anything else (extra
/// arguments, redirections, several `%*` lines) is `None`
fn shim_step(path: &Path) -> Option<Step> {
    if !is_batch(path) {
        return None;
    }
    let dir = path.parent()?;
    let text = std::fs::read_to_string(path).ok()?;
    let tokens = launch_tokens(&text)?;
    let sets = set_values(&text);
    let existing = |token: &str| {
        values_of(token, &sets)
            .into_iter()
            .filter_map(|value| shim_path(dir, &value))
            .find(|target| target.is_file())
    };
    match tokens.as_slice() {
        [program] => {
            let program = existing(program.as_str()).filter(|p| p != path)?;
            let direct = has_extension_in(&program, &["exe"]) && !is_interpreter(&program);
            (direct || is_batch(&program)).then_some(Step::Program(program))
        }
        [node, script] if is_node(node, &sets) => {
            let script = existing(script.as_str()).filter(|s| is_script(s))?;
            Some(Step::Node {
                dir: dir.to_path_buf(),
                script,
            })
        }
        _ => None,
    }
}

/// The tokens before `%*` on the shim's one launching line, after its last
/// unquoted `&` or `|` (cmd-shim's `... & "%_prog%" "<script>" %*`).
/// `None` when no line or several pass `%*`, or anything follows it
fn launch_tokens(text: &str) -> Option<Vec<String>> {
    let mut launching = text.lines().filter(|line| line.contains("%*"));
    let line = launching.next()?;
    if launching.next().is_some() {
        return None;
    }
    let (before, after) = line.split_once("%*")?;
    if !after.trim().is_empty() {
        return None;
    }
    let mut start = 0;
    let mut quoted = false;
    for (i, c) in before.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '&' | '|' if !quoted => start = i + 1,
            _ => {}
        }
    }
    let mut tokens = Vec::new();
    let mut current = String::new();
    quoted = false;
    for c in before[start..].chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            // Characters cmd acts on outside quotes: not a plain launch
            '<' | '>' | '^' | '(' | ')' if !quoted => return None,
            c => current.push(c),
        }
    }
    if quoted {
        return None;
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    if let Some(rest) = tokens
        .first()
        .and_then(|first| first.strip_prefix('@'))
        .map(str::to_string)
    {
        tokens[0] = rest;
    }
    if tokens
        .first()
        .is_some_and(|t| t.eq_ignore_ascii_case("call"))
    {
        tokens.remove(0);
    }
    Some(tokens)
}

/// `SET NAME=value` and `SET "NAME=value"` lines, names lowercased
fn set_values(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim_start().trim_start_matches('@').trim_start();
            let keyword = line.get(..4)?;
            if !keyword.eq_ignore_ascii_case("set ") {
                return None;
            }
            let rest = line[4..].trim();
            let rest = rest
                .strip_prefix('"')
                .and_then(|r| r.strip_suffix('"'))
                .unwrap_or(rest);
            let (name, value) = rest.split_once('=')?;
            Some((name.trim().to_ascii_lowercase(), value.to_string()))
        })
        .collect()
}

/// A token's possible values: every value set for `%NAME%`, else itself
fn values_of(token: &str, sets: &[(String, String)]) -> Vec<String> {
    let name = token
        .strip_prefix('%')
        .and_then(|t| t.strip_suffix('%'))
        .filter(|name| !name.is_empty() && !name.contains('%'));
    match name {
        Some(name) => sets
            .iter()
            .filter(|(set, _)| set.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .collect(),
        None => vec![token.to_string()],
    }
}

/// Whether `token` names node (`node`, `...\node.exe`, or a variable set
/// to one)
fn is_node(token: &str, sets: &[(String, String)]) -> bool {
    let values = values_of(token, sets);
    !values.is_empty()
        && values.iter().all(|value| {
            let name = value
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            name == "node" || name == "node.exe"
        })
}

/// A path a shim names: relative to its folder (`%~dp0`, `%dp0%`) or
/// absolute. `None` for anything still holding a variable
fn shim_path(dir: &Path, value: &str) -> Option<PathBuf> {
    let relative = value
        .strip_prefix("%dp0%")
        .or_else(|| value.strip_prefix("%~dp0"));
    match relative {
        Some(rest) if !rest.contains('%') => Some(
            rest.split(['\\', '/'])
                .filter(|part| !part.is_empty())
                .fold(dir.to_path_buf(), |path, part| path.join(part)),
        ),
        Some(_) => None,
        None if value.contains('%') => None,
        None => Some(PathBuf::from(value)).filter(|target| target.is_absolute()),
    }
}

/// The `node.exe` beside the shim (npm's own layout), else `node` on
/// `PATH`, else the bare name for the spawn to report
fn node_for(shim_dir: &Path, path_var: Option<&OsStr>) -> PathBuf {
    Some(shim_dir.join("node.exe"))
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

    /// A shim `name.cmd` holding `body` in a fresh folder on `PATH`
    fn shim(name: &str, body: &str) -> (tempfile::TempDir, PathBuf, OsString) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("{name}.cmd"));
        std::fs::write(&path, body).unwrap();
        let path_var = path_of(&[dir.path()]);
        (dir, path, path_var)
    }

    /// Node's own `npx.cmd`: a helper script set first, the launched one
    /// passed on the last line
    const NODE_NPX: &str = "@ECHO OFF\r\nSETLOCAL\r\n\
        SET \"NODE_EXE=%~dp0\\node.exe\"\r\n\
        IF NOT EXIST \"%NODE_EXE%\" (\r\n  SET \"NODE_EXE=node\"\r\n)\r\n\
        SET \"NPM_PREFIX_JS=%~dp0\\node_modules\\npm\\bin\\npm-prefix.js\"\r\n\
        SET \"NPX_CLI_JS=%~dp0\\node_modules\\npm\\bin\\npx-cli.js\"\r\n\
        FOR /F \"delims=\" %%F IN ('CALL \"%NODE_EXE%\" \"%NPM_PREFIX_JS%\"') DO (\r\n\
          SET \"NPM_PREFIX_NPX_CLI_JS=%%F\\node_modules\\npm\\bin\\npx-cli.js\"\r\n)\r\n\
        IF EXIST \"%NPM_PREFIX_NPX_CLI_JS%\" (\r\n  SET \"NPX_CLI_JS=%NPM_PREFIX_NPX_CLI_JS%\"\r\n)\r\n\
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
    fn an_exact_program_shim_resolves_to_the_program() {
        let (dir, _, path) = shim("tool", "@ECHO OFF\r\n\"%~dp0\\real\\tool.exe\" %*\r\n");
        let exe = dir.path().join("real").join("tool.exe");
        touch(&exe);
        let args = strings(&["& calc", "@scope/pkg@1.2.3"]);
        let launch = plan("tool", &args, Some(&path)).unwrap();
        assert_eq!(launch, Launch { program: exe, args });
    }

    #[test]
    fn a_powershell_shim_never_drops_its_own_arguments() {
        let (dir, shim_path, path) = shim(
            "tool",
            "@ECHO OFF\r\n\"%~dp0\\powershell.exe\" -NoProfile -File \"%~dp0\\x.ps1\" %*\r\n",
        );
        touch(&dir.path().join("powershell.exe"));
        touch(&dir.path().join("x.ps1"));
        // Never `powershell.exe & calc`: the shim stays opaque
        assert!(plan("tool", &strings(&["& calc"]), Some(&path)).is_err());
        let launch = plan("tool", &strings(&["ok"]), Some(&path)).unwrap();
        assert_eq!(launch.program, shim_path);
        assert_eq!(launch.args, strings(&["ok"]));
    }

    #[test]
    fn a_python_shim_never_drops_its_own_arguments() {
        let (dir, shim_path, path) = shim("tool", "@\"%~dp0\\python.exe\" \"%~dp0\\t.py\" %*\r\n");
        touch(&dir.path().join("python.exe"));
        touch(&dir.path().join("t.py"));
        assert!(plan("tool", &strings(&["-c", "%PATH%"]), Some(&path)).is_err());
        let launch = plan("tool", &strings(&["-c", "print(1)"]), Some(&path)).unwrap();
        // Still the shim, so python gets its script first: never `python -c`
        assert_eq!(launch.program, shim_path);
    }

    #[test]
    fn a_shim_launching_an_interpreter_alone_is_not_seen_through() {
        for interpreter in ["python.exe", "pwsh.exe", "node.exe", "cmd.exe", "wsl.exe"] {
            let body = format!("@\"%~dp0\\{interpreter}\" %*\r\n");
            let (dir, shim_path, path) = shim("tool", &body);
            touch(&dir.path().join(interpreter));
            assert!(
                plan("tool", &strings(&["& calc"]), Some(&path)).is_err(),
                "{interpreter}"
            );
            let launch = plan("tool", &strings(&["-e"]), Some(&path)).unwrap();
            assert_eq!(launch.program, shim_path, "{interpreter}");
        }
    }

    #[test]
    fn an_opaque_batch_file_refuses_every_shell_metacharacter() {
        let (_dir, shim_path, path) = shim("tool", "@echo off\r\nsomething-else %*\r\n");
        for evil in EVIL {
            let error = plan("tool", &strings(&["ok", evil]), Some(&path)).unwrap_err();
            assert!(error.contains("batch file"), "{evil}: {error}");
        }
        // Ordinary arguments, a path with spaces among them, still start it
        let launch = plan("tool", &strings(NORMAL), Some(&path)).unwrap();
        assert_eq!(launch.program, shim_path);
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
    fn a_shim_wrapping_the_shell_is_opaque() {
        let dir = tempfile::tempdir().unwrap();
        let cmd_exe = dir.path().join("cmd.exe");
        touch(&cmd_exe);
        let shim = dir.path().join("wrap.cmd");
        std::fs::write(
            &shim,
            format!("@\"{}\" /c something %*\r\n", cmd_exe.display()),
        )
        .unwrap();
        let path = path_of(&[dir.path()]);
        assert!(plan("wrap", &strings(&["& calc"]), Some(&path)).is_err());
    }
}
