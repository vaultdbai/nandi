"""Nandi runtime: a sandboxed MCP tool server.

The container only executes tools. It never calls an LLM and never holds API
keys — the host (Rust) runs the agent loop and dispatches tool calls here over
MCP on stdio: `docker exec -i <container> python /opt/nandi/app.py --stdio`.
The container sits on an internal network with no published ports, so stdio
through Docker is the only way in.

File tools reach two roots: WORKDIR (relative paths land there) and the
folders the user shared with this agent, mounted by the host at
FOLDERS/<id> (read-only unless shared for writing). The mounts' own
read-only flag is the boundary: these tools widen nothing `shell` can't
already do. Every failure is raised with a message that names the fix, so
the model can correct itself and the user sees why.
"""

import os
import signal
import subprocess
import sys
from pathlib import Path

from mcp.server.mcpserver import MCPServer

WORKDIR = Path("/agent/workdir").resolve()
FOLDERS = Path("/agent/folders")
# agent.md `shell_timeout_s`, passed by the host; 30s when it's absent
SHELL_TIMEOUT_SECONDS = int(os.environ.get("NANDI_SHELL_TIMEOUT_SECONDS") or 30)
# Keeps a runaway command from flooding the LLM context
MAX_OUTPUT_CHARS = 100_000

mcp = MCPServer(
    name="nandi-runtime",
    instructions=(
        f"Sandboxed tools. Relative file paths are in your work folder, {WORKDIR}. "
        f"Folders the user shared with you are at {FOLDERS}/<name>: give their "
        "full path. They are read-only unless shared for writing."
    ),
)


def shared_folders() -> list[str]:
    """The shared folders mounted in this container, by name"""
    try:
        return sorted(entry.name for entry in FOLDERS.iterdir() if entry.is_dir())
    except OSError:
        return []


def allowed_roots() -> str:
    """Where file paths may point, for error messages"""
    names = shared_folders()
    shared = (
        ", ".join(f"{FOLDERS}/{name}" for name in names)
        if names
        else "none are shared with you"
    )
    return (
        f"Use a path relative to your work folder {WORKDIR}, "
        f"or one inside a shared folder ({shared})."
    )


def is_read_only(folder: Path) -> bool:
    try:
        return bool(os.statvfs(folder).f_flag & os.ST_RDONLY)
    except OSError:
        return False


def resolve(path: str) -> tuple[Path, Path]:
    """Resolves `path` (relative to WORKDIR, or absolute) to `(file, root)`:
    inside WORKDIR, or inside one shared folder `FOLDERS/<id>`. Anything
    else is refused, including escapes via `..` or symlinks."""
    if not path or not path.strip():
        raise ValueError(f"Give a file path. {allowed_roots()}")
    candidate = Path(path.strip())
    if not candidate.is_absolute():
        candidate = WORKDIR / candidate
    resolved = candidate.resolve()
    if resolved == WORKDIR or WORKDIR in resolved.parents:
        return resolved, WORKDIR
    # `..` is undone before the folder is picked, so it can't hop folders
    lexical = Path(os.path.normpath(candidate))
    try:
        inside = lexical.relative_to(FOLDERS)
    except ValueError:
        raise ValueError(f"{path} is outside your folders. {allowed_roots()}") from None
    if not inside.parts:
        raise ValueError(f"{path} is the list of shared folders, not one of them. {allowed_roots()}")
    root = FOLDERS / inside.parts[0]
    if not root.is_dir():
        raise ValueError(f"No folder named '{inside.parts[0]}' is shared with you. {allowed_roots()}")
    root = root.resolve()
    if resolved != root and root not in resolved.parents:
        raise ValueError(f"{path} leads outside the shared folder {FOLDERS}/{inside.parts[0]}")
    return resolved, root


def describe(error: OSError, path: str) -> str:
    """An OS error as one plain sentence naming the path"""
    return f"{path}: {error.strerror or error}"


def truncate(text: str) -> str:
    if len(text) <= MAX_OUTPUT_CHARS:
        return text
    omitted = len(text) - MAX_OUTPUT_CHARS
    return f"{text[:MAX_OUTPUT_CHARS]}\n[... {omitted} characters truncated]"


@mcp.tool()
def shell(cmd: str) -> dict:
    """Run a shell command in the workdir. Times out after the agent's shell
    timeout (30 seconds unless its agent.md sets `shell_timeout_s`)."""
    # New session so a timeout can kill the whole process group, not just sh
    proc = subprocess.Popen(
        cmd,
        shell=True,
        cwd=WORKDIR,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        errors="replace",
        start_new_session=True,
    )
    try:
        stdout, stderr = proc.communicate(timeout=SHELL_TIMEOUT_SECONDS)
        exit_code = proc.returncode
    except subprocess.TimeoutExpired:
        os.killpg(proc.pid, signal.SIGKILL)
        stdout, stderr = proc.communicate()
        stderr += f"\n[timed out after {SHELL_TIMEOUT_SECONDS}s]"
        exit_code = -1

    return {
        "stdout": truncate(stdout),
        "stderr": truncate(stderr),
        "exit_code": exit_code,
    }


@mcp.tool()
def read_file(path: str) -> str:
    """Read a UTF-8 text file: a path relative to your work folder
    (/agent/workdir), or inside a shared folder (/agent/folders/<name>/...)."""
    target, _ = resolve(path)
    if target.is_dir():
        raise ValueError(f"{path} is a folder: use list_dir")
    try:
        return truncate(target.read_text(errors="replace"))
    except FileNotFoundError:
        raise ValueError(f"{path} doesn't exist") from None
    except OSError as e:
        raise ValueError(f"Can't read {describe(e, path)}") from None


@mcp.tool()
def write_file(path: str, content: str) -> str:
    """Create or overwrite a UTF-8 text file, creating parent folders: a
    path relative to your work folder (/agent/workdir), or inside a folder
    shared with you for writing (/agent/folders/<name>/...)."""
    target, root = resolve(path)
    if target == root:
        raise ValueError(f"{path} is a folder: name a file inside it")
    if root != WORKDIR and is_read_only(root):
        raise ValueError(
            f"{root.name} is shared read-only with this agent: write in your "
            f"work folder {WORKDIR} instead, or ask the user for write access"
        )
    if target.is_dir():
        raise ValueError(f"{path} is a folder: name a file inside it")
    try:
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content)
    except OSError as e:
        raise ValueError(f"Can't write {describe(e, path)}") from None
    return f"Wrote {len(content)} characters to {target}"


@mcp.tool()
def list_dir(path: str = ".") -> list[str]:
    """List a folder (subfolders end with '/'): a path relative to your work
    folder (/agent/workdir), a shared folder (/agent/folders/<name>), or
    /agent/folders for the folders shared with you."""
    if Path(os.path.normpath(path.strip() or ".")) == FOLDERS:
        return [f"{name}/" for name in shared_folders()]
    folder, _ = resolve(path)
    if not folder.is_dir():
        raise ValueError(f"{path} isn't a folder" if folder.exists() else f"{path} doesn't exist")
    try:
        return sorted(
            f"{entry.name}/" if entry.is_dir() else entry.name
            for entry in folder.iterdir()
        )
    except OSError as e:
        raise ValueError(f"Can't list {describe(e, path)}") from None


def main() -> None:
    if "--stdio" not in sys.argv:
        sys.exit("Run with --stdio (Nandi starts it with docker exec)")
    mcp.run(transport="stdio")


if __name__ == "__main__":
    main()
