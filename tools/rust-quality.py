"""Enforce Rust structure on the working tree or on the exact Git index."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib

import rust_architecture

ROOT = Path(__file__).resolve().parents[1]
TOOL = Path("tools/rust-quality/Cargo.toml")
LINTS = (
    "clippy::cognitive_complexity",
    "clippy::type_complexity",
    "clippy::too_many_arguments",
    "clippy::fn_params_excessive_bools",
)


def git_files(*args, patterns=("*.rs",)):
    data = subprocess.check_output(["git", *args, "-z", "--", *patterns], cwd=ROOT)
    return set(data.decode("utf-8").split("\0")) - {""}


def cargo():
    command = ["cargo"]
    if os.name == "nt":
        version = tomllib.loads((ROOT / "rust-toolchain.toml").read_text("utf-8"))
        command.append(f"+{version['toolchain']['channel']}-x86_64-pc-windows-msvc")
    return command


def structure(directory, files):
    command = [*cargo(), "run", "--quiet", "--locked", "--manifest-path", ROOT / TOOL]
    paths = "".join(f"{path}\0" for path in sorted(files))
    return subprocess.run(command, cwd=directory, input=paths.encode("utf-8")).returncode


def staged_diagnostic(message, paths, workspace):
    if message["level"] == "error":
        return True
    if not (message.get("code") or {}).get("code", "").startswith("clippy::"):
        return False
    return any(
        span["is_primary"] and (workspace / span["file_name"]).resolve() in paths
        for span in message["spans"]
    )


def staged_clippy(directory, manifest, paths):
    args = [*cargo(), "clippy", "--locked", "--workspace", "--all-targets",
            "--manifest-path", manifest, "--message-format=json", "--"]
    args.extend(["-Wclippy::all", "-Wclippy::pedantic"])
    args.extend(f"--force-warn={lint}" for lint in LINTS)
    env = dict(os.environ, CARGO_TARGET_DIR=str(ROOT / "target/quality-index"),
               CLIPPY_CONF_DIR=str(directory))
    failed = False
    with subprocess.Popen(args, cwd=directory, env=env, stdout=subprocess.PIPE) as proc:
        for line in proc.stdout:
            event = json.loads(line)
            if event["reason"] != "compiler-message":
                continue
            message = event["message"]
            if staged_diagnostic(message, paths, directory / manifest.parent):
                print(message["rendered"], file=sys.stderr, end="")
                failed = True
        return proc.wait() or int(failed)


def staged():
    files = git_files("diff", "--cached", "--name-only", "--no-renames", "--diff-filter=AMT")
    metadata = git_files("diff", "--cached", "--name-only", "--no-renames",
                         patterns=("Cargo.toml", "*/Cargo.toml", "clippy.toml", "Cargo.lock"))
    if not files and not metadata:
        return 0
    with tempfile.TemporaryDirectory(prefix="pc-manager-index-") as temp:
        directory = Path(temp)
        subprocess.run(["git", "checkout-index", "--all", f"--prefix={directory.as_posix()}/"],
                       cwd=ROOT, check=True)
        rust_architecture.check(directory, cargo())
        if not files:
            return 0
        result = structure(directory, files)
        if result:
            return result
        manifests = {TOOL if Path(name).is_relative_to(TOOL.parent) else Path("Cargo.toml")
                     for name in files}
        paths = {(directory / name).resolve() for name in files}
        for manifest in sorted(manifests):
            result = staged_clippy(directory, manifest, paths)
            if result:
                return result
    return 0


def full_clippy():
    for manifest in (TOOL, Path("Cargo.toml")):
        command = [*cargo(), "clippy", "--locked", "--workspace", "--all-targets",
                   "--manifest-path", manifest, "--", "-D", "warnings"]
        command.extend(["-Dclippy::all", "-Dclippy::pedantic"])
        command.extend(f"-F{lint}" for lint in LINTS)
        result = subprocess.run(command, cwd=ROOT, env=dict(os.environ, CLIPPY_CONF_DIR=str(ROOT)))
        if result.returncode:
            return result.returncode
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--staged", action="store_true", help="check staged Rust and run Clippy")
    mode.add_argument("--clippy", action="store_true", help="lint the analyzer and workspace")
    mode.add_argument("--architecture", action="store_true", help="check the Cargo layers")
    args = parser.parse_args()
    if args.staged:
        return staged()
    if args.architecture:
        rust_architecture.check(ROOT, cargo())
        return 0
    if args.clippy:
        return full_clippy()
    files = git_files("ls-files", "--cached", "--others", "--exclude-standard")
    return structure(ROOT, files - git_files("ls-files", "--deleted"))


if __name__ == "__main__":
    sys.exit(main())
