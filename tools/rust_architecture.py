"""Check all Cargo dependency edges, including platform, build and test dependencies."""
from pathlib import Path
import json
import subprocess
import tomllib

IPC = "interprocess-communication"
NATIVE = "windows-native"
CLIENT = {"domain", IPC}
HOST = CLIENT | {NATIVE, "application"}
LAYERS = {
    "domain": ("domain", set()),
    "application": ("application", {"domain"}),
    IPC: ("infrastructure/interprocess_communication", {"domain"}),
    NATIVE: ("infrastructure/windows_native", {"domain"}),
    "pc-manager-core": ("processes/core", HOST),
    "phone-protocol": ("infrastructure/phone_protocol", set()),
    "pc-manager-android": ("processes/android", {"phone-protocol"}),
    "pc-manager-session": ("processes/session", HOST | {"phone-protocol"}),
    "pc-manager": ("processes/manager", CLIENT | {"application"}),
    "pc-manager-tray": ("processes/tray", CLIENT),
    "pc-manager-maintenance": ("processes/maintenance", CLIENT),
}
EXTERNAL = {"domain": set(), "application": {"base64", "sha2"}}
THRESHOLDS = {
    "cognitive-complexity-threshold": 15,
    "type-complexity-threshold": 150,
    "too-many-arguments-threshold": 5,
    "max-fn-params-bools": 1,
}


def check_edge(name, dependency):
    target = dependency["name"]
    allowed = LAYERS[name][1]
    if dependency.get("path") or target in LAYERS:
        if target not in allowed or not dependency.get("path"):
            return f"{name} -> {target}: forbidden dependency"
    elif name in EXTERNAL and target not in EXTERNAL[name]:
        return f"{name} -> {target}: external dependency in inner layer"
    return None


def check_package(root, package):
    name = package["name"]
    if name not in LAYERS:
        yield f"{name}: unclassified workspace package"
        return
    manifest = Path(package["manifest_path"])
    if manifest.resolve() != (root / "src" / LAYERS[name][0] / "Cargo.toml").resolve():
        yield f"{name}: unexpected location {manifest}"
    for dep in package["dependencies"]:
        error = check_edge(name, dep)
        if error:
            yield error
        elif dep.get("path") and Path(dep["path"]).resolve() != (
            root / "src" / LAYERS[dep["name"]][0]
        ).resolve():
            yield f"{name}: noncanonical source for {dep['name']}"


def violations(root, packages):
    config = tomllib.loads((root / "clippy.toml").read_text("utf-8"))
    for key, limit in THRESHOLDS.items():
        value = config.get(key)
        if type(value) is not int or not 0 < value <= limit:
            yield f"clippy.toml: expected {key} <= {limit}"
    for name in sorted(LAYERS.keys() - {p["name"] for p in packages}):
        yield f"{name}: missing workspace package"
    for package in packages:
        yield from check_package(root, package)


def check(root, cargo):
    command = [*cargo, "metadata", "--locked", "--no-deps", "--format-version", "1"]
    metadata = json.loads(subprocess.check_output(command, cwd=root))
    problems = list(violations(root, metadata["packages"]))
    if problems:
        raise SystemExit("\n".join(problems))
    print(f"Rust architecture: {len(metadata['packages'])} packages checked", flush=True)
