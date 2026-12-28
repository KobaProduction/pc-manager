"""Produce the fixed HACS asset from committed files in the product repository."""
from io import BytesIO
import json
import os
from pathlib import Path, PurePosixPath
import re
import zipfile

from component_versions import git, release_tag, version_at_head

COMPONENT = "custom_components/pc_manager"
ASSET = "pc_manager.zip"


def component_files(source, ref, version):
    raw = git(source, "archive", "--format=zip", f"{ref}:{COMPONENT}", binary=True)
    with zipfile.ZipFile(BytesIO(raw)) as archive:
        files = {path: archive.read(path) for path in archive.namelist()
                 if not path.endswith(("/", ".pyc")) and "__pycache__" not in PurePosixPath(path).parts}
    manifest = json.loads(files["manifest.json"])
    if manifest["domain"] != "pc_manager" or "__init__.py" not in files:
        raise ValueError("Invalid PC Manager integration")
    manifest["version"] = version
    files["manifest.json"] = (json.dumps(manifest, ensure_ascii=False, indent=2) + "\n").encode()
    return files


def archive_bytes(source, channel, *, companion=False):
    if channel not in {"nightly", "stable"}:
        raise ValueError("Invalid channel")
    config = json.loads(git(source, "show", "HEAD:hacs.json"))
    if config.get("zip_release") is not True or config.get("filename") != ASSET:
        raise ValueError("hacs.json must select pc_manager.zip")
    base, distance, version = version_at_head(source, "ha")
    ref = "HEAD"
    if companion and (channel == "stable" or not distance):
        # A stable app release cannot promote unpublished integration changes.
        ref = base
        version = re.fullmatch(r"(?:ha-)?v(\d+\.\d+\.\d+)(?:-alpha\.\d+)?", base)[1]
    else:
        version = release_tag("ha", channel, version)
    files = component_files(source, ref, version)
    output = BytesIO()
    with zipfile.ZipFile(output, "w") as archive:
        for path, data in sorted(files.items()):
            # Fixed metadata makes the downloaded Actions artifact verifiable byte for byte.
            info = zipfile.ZipInfo(path)
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            archive.writestr(info, data, compress_type=zipfile.ZIP_DEFLATED)
    return version, output.getvalue()


def package(source, output, channel, *, companion=False):
    version, payload = archive_bytes(source, channel, companion=companion)
    output.mkdir(parents=True, exist_ok=True)
    path = output / ASSET
    path.write_bytes(payload)
    print(f"HACS {version} -> {path}")
    return path


def verify_package(source, directory, channel, tag, commit):
    version, payload = archive_bytes(source, channel)
    path = directory / ASSET
    if (version != tag or git(source, "rev-parse", "HEAD") != commit
            or path.read_bytes() != payload):
        raise ValueError("HACS archive, tag or source commit mismatch")
    if channel == "stable" and git(source, "rev-parse", f"ha-v{version}^{{commit}}") != commit:
        raise ValueError("Missing matching Home Assistant promotion tag")
    return path


if __name__ == "__main__":
    package(Path.cwd(), Path("dist/ha"), os.environ["PC_MANAGER_CHANNEL"])
