"""Build the HACS distribution tree and installable ZIP without editing the checkout."""
import json
import os
from pathlib import Path
import shutil
import zipfile

from component_versions import release_tag, version_at_head


def package(source, output, channel):
    if channel not in {"nightly", "stable"}:
        raise ValueError("Invalid channel")
    _, _, version = version_at_head(source, "ha")
    published = version + ("b0" if channel == "nightly" else "")
    target = output / "repository"
    component = target / "custom_components" / "pc_manager"
    shutil.copytree(source / "custom_components" / "pc_manager", component,
                    ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))
    manifest = component / "manifest.json"
    data = json.loads(manifest.read_text(encoding="utf-8"))
    data["version"] = published
    manifest.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    config = json.loads((source / "hacs.json").read_text(encoding="utf-8"))
    config.update(zip_release=True, filename="pc_manager.zip")
    (target / "hacs.json").write_text(json.dumps(config, indent=2) + "\n", encoding="utf-8")
    shutil.copyfile(source / "LICENSE", target / "LICENSE")
    shutil.copyfile(source / "docs/remote-control.md", target / "README.md")
    with zipfile.ZipFile(output / "pc_manager.zip", "w", zipfile.ZIP_DEFLATED) as archive:
        for path in sorted(component.rglob("*")):
            if path.is_file():
                archive.write(path, path.relative_to(component).as_posix())
    print(f"{release_tag('ha', channel, version)} -> HACS v{published}")


if __name__ == "__main__":
    package(Path.cwd(), Path("dist/ha"), os.environ["PC_MANAGER_CHANNEL"])
