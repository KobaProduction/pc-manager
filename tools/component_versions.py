"""Component ownership and first-parent version histories used by packaging and CI."""
from collections import defaultdict
from functools import lru_cache
import re
import subprocess
import tomllib

PREFIX = {"desktop": "v", "android": "android-v", "ha": "ha-v"}
COMMON = ("src/infrastructure/phone_protocol/", "tools/package-rust-notices.py", "rust-toolchain.toml")
ANDROID = ("src/processes/android/", "packaging/android/", "tools/build-android.ps1")
DESKTOP = ("src/", "assets/", "packaging/windows/", "packaging/linux/", "packaging/licenses/",
           "tools/build-rust-installer.ps1", "tools/build-linux-packages.sh")
HA = ("custom_components/pc_manager/", "hacs.json", "tools/package_ha.py")
ROOTS = {"android": {"pc-manager-android"}, "desktop": {
    "pc-manager", "pc-manager-core", "pc-manager-maintenance", "pc-manager-session", "pc-manager-tray"}}


def git(source, *arguments, binary=False):
    result = subprocess.run(
        ["git", "-C", str(source), *arguments], capture_output=True, check=True
    ).stdout
    return result if binary else result.decode("utf-8").strip()


def owners(path):
    if path.startswith("src/infrastructure/phone_protocol/examples/") or path.startswith("src/processes/android/examples/"):
        return set()
    if path.startswith(COMMON):
        return {"desktop", "android"}
    if path.startswith(ANDROID):
        return {"android"}
    if path.startswith(HA):
        return {"ha"}
    if path.startswith(DESKTOP):
        return {"desktop"}
    if path == "LICENSE":
        return set(PREFIX)
    return set()


@lru_cache(maxsize=32)
def graph(source, revision):
    """Only dependencies reachable from a product may advance it on lockfile updates."""
    try:
        data = tomllib.loads(git(source, "show", f"{revision}:Cargo.lock"))
    except subprocess.CalledProcessError:
        return {}
    packages = defaultdict(list)
    for package in data.get("package", []):
        packages[package["name"]].append(package)
    return packages


def dependencies(source, revision, product):
    packages = graph(source, revision)
    pending = list(ROOTS[product])
    result = {}
    while pending:
        reference = pending.pop()
        name, *version = reference.split()
        for package in packages.get(name, []):
            key = (name, package["version"], package.get("source"))
            if key in result or (version and version[0] != package["version"]):
                continue
            result[key] = package
            pending.extend(package.get("dependencies", []))
    return result


def workspace(source, revision, product):
    try:
        data = tomllib.loads(git(source, "show", f"{revision}:Cargo.toml"))
    except subprocess.CalledProcessError:
        data = {}
    shared = data.setdefault("workspace", {})
    packages = {key[0] for key in dependencies(source, revision, product)}
    for field in ("members", "default-members"):
        members = shared.pop(field, [])
        shared[field] = sorted(path for path in members if product in owners(path + "/"))
    entries = shared.pop("dependencies", {})
    shared["dependencies"] = {
        key: value for key, value in entries.items()
        if (value.get("package", key) if isinstance(value, dict) else key) in packages
    }
    return data


def affected(source, before, after, paths):
    changed = set().union(*(owners(path) for path in paths))
    if "Cargo.lock" in paths:
        for component in ROOTS.keys() - changed:
            if dependencies(source, before, component) != dependencies(source, after, component):
                changed.add(component)
    if "Cargo.toml" in paths:
        for component in ROOTS.keys() - changed:
            if workspace(source, before, component) != workspace(source, after, component):
                changed.add(component)
    return changed


def changed_between(source, before, after="HEAD"):
    paths = git(source, "diff", "--no-renames", "--name-only", "-z", before, after).split("\0")
    return affected(source, before, after, paths)


def revision_count(source, tag, product):
    history = git(source, "log", "--first-parent", "--diff-merges=first-parent", "--no-renames",
                  "--format=%x1e%H", "--name-only", "-z", f"{tag}..HEAD", binary=True).decode("utf-8")
    count = 0
    for entry in history.split("\x1e")[1:]:
        commit, _, paths = entry.partition("\0")
        count += product in affected(source, commit + "^1", commit, paths.lstrip("\n").split("\0"))
    return count


def baseline(source, product, exclude=None):
    prefix = PREFIX[product]
    arguments = ["describe", "--tags", "--first-parent", "--abbrev=0",
                 "--match", prefix + "[0-9]*.[0-9]*.[0-9]*"]
    if exclude:
        arguments.extend(["--exclude", exclude])
    try:
        return git(source, *arguments)
    except subprocess.CalledProcessError:
        if product == "desktop":
            raise
    # Until the first product tag, inherit the last common series once. Later
    # desktop tags must never reset Android or Home Assistant.
    split = git(source, "log", "--first-parent", "--diff-filter=A", "-1", "--format=%H",
                "--", "tools/component_versions.py")
    point = split + "^1" if split else "HEAD"
    return git(source, "describe", "--first-parent", "--tags", "--abbrev=0",
               "--match", "v[0-9]*.[0-9]*.[0-9]*", point)


def version_at_head(source, product, exclude=None):
    tag = baseline(source, product, exclude)
    match = re.fullmatch(r"(?:android-|ha-)?v(\d+)\.(\d+)\.(\d+)(?:-alpha\.\d+)?", tag)
    if not match:
        raise ValueError(f"Unsupported Git version tag: {tag}")
    major, minor, patch = map(int, match.groups())
    distance = revision_count(source, tag, product)
    return tag, distance, f"{major}.{minor}.{patch + distance}"


def release_tag(product, channel, version):
    if product == "ha":
        # Numeric tags are HACS versions and cannot become desktop v* baselines.
        return version + ("b0" if channel == "nightly" else "")
    if channel == "nightly":
        return f"{product}-nightly-{version}"
    return PREFIX[product] + version
