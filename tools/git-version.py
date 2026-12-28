"""Resolve every build's identity from Git; never assign or write a version."""

import argparse
import hashlib
import json
from pathlib import Path
import os
import subprocess
import sys


sys.path.insert(0, str(Path(__file__).parent))
from component_versions import PREFIX, git, release_tag, version_at_head


def resolve(source, product="desktop", channel="stable"):
    if git(source, "rev-parse", "--is-shallow-repository") != "false":
        raise ValueError("Versioning requires complete Git history and tags (fetch-depth: 0).")
    tag, distance, version = version_at_head(source, product)
    revision = git(source, "rev-parse", "HEAD")
    tag_name = release_tag(product, channel, version)
    diff = git(source, "diff", "--no-ext-diff", "--no-renames", "--diff-filter=CDMRTUXB", "--binary", "HEAD", binary=True)
    added = git(source, "diff", "--no-ext-diff", "--no-renames", "--diff-filter=A", "--name-only", "-z", "HEAD", binary=True)
    untracked = git(source, "ls-files", "--others", "--exclude-standard", "-z", binary=True)
    new_files = (set(added.split(b"\0")) | set(untracked.split(b"\0"))) - {b""}
    dirty = bool(diff or new_files)
    digest = hashlib.sha256(diff)
    for name in sorted(new_files):
        if name:
            path = source / name.decode("utf-8")
            content = path.read_bytes() if not path.is_symlink() else str(path.readlink()).encode("utf-8")
            digest.update(name + b"\0" + hashlib.sha256(content).digest())
    # Keep the full commit plus a 128-bit content fingerprint within the IPC's 96-character identity limit.
    dirty_hash = digest.hexdigest()[:32] if dirty else ""
    build = f"g{revision}" + (f".dirty.{dirty_hash}" if dirty else "")
    package_hash = hashlib.sha256(build.encode("ascii")).hexdigest()[:12]
    suffix = f"-dirty-{package_hash}" if dirty else ""
    files = git(source, "ls-files", "--cached", "--others", "--exclude-standard", "-z", binary=True)
    inputs = [(source / name.decode("utf-8")).as_posix() for name in files.split(b"\0") if name and (source / name.decode("utf-8")).exists()]
    for name in ("HEAD", "index", "packed-refs", f"refs/tags/{tag}"):
        path = source / git(source, "rev-parse", "--git-path", name)
        if path.exists():
            inputs.append(path.as_posix())
    branch = subprocess.run(["git", "-C", str(source), "symbolic-ref", "-q", "HEAD"], capture_output=True)
    if branch.returncode == 0:
        inputs.append((source / git(source, "rev-parse", "--git-path", branch.stdout.decode().strip())).as_posix())
    return {
        "identity": {"version": version, "displayVersion": version, "build": build,
                     "commit": revision, "baseTag": tag, "distance": distance, "dirty": dirty,
                     "channel": channel, "component": product, "sequence": 0, "releaseTag": tag_name,
                     "packageSuffix": suffix},
        "inputs": inputs,
        "gitDirectories": [(source / git(source, "rev-parse", "--git-path", "packed-refs")).parent.as_posix(),
                           (source / git(source, "rev-parse", "--git-path", "refs/tags")).as_posix()],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--component", choices=PREFIX, default="desktop")
    parser.add_argument("--channel", choices=("nightly", "stable"),
                        default=os.environ.get("PC_MANAGER_CHANNEL", "stable"))
    arguments = parser.parse_args()
    try:
        print(json.dumps(resolve(arguments.source.resolve(), arguments.component, arguments.channel), ensure_ascii=True))
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        print(f"Git version resolution failed: {error}. Fetch version tags; no manual fallback is used.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
