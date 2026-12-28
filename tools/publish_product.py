"""Validate and publish a single immutable PC Manager release from CI."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

from component_versions import release_tag
from package_ha import package, verify_package


def validate(directory, product, channel, commit, tag):
    formats = {"desktop": {".exe", ".deb", ".rpm"}, "android": {".apk"}}[product]
    packages = [item for item in directory.iterdir() if item.suffix in formats]
    if len(packages) != len(formats) or {item.suffix for item in packages} != formats:
        raise ValueError("Missing or duplicate product packages")
    assets = []
    for package in sorted(packages):
        sidecar = package.with_name(package.name + ".identity.json")
        data = json.loads(sidecar.read_text(encoding="utf-8"))
        with package.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        if (digest != data["artifactSha256"].lower() or data["dirty"] or data["commit"] != commit
                or data["component"] != product or data["channel"] != channel
                or data["build"] != "g" + commit or data["releaseTag"] != tag
                or tag != release_tag(product, channel, data["version"])):
            raise ValueError(f"Unverified release package: {package.name}")
        if product == "android":
            expected = "com.kobaproduction.pcmanager" + (".nightly" if channel == "nightly" else "")
            if data["androidPackage"] != expected or set(data["abi"]) != {"arm64-v8a", "x86_64"}:
                raise ValueError("Invalid Android package identity or missing architecture")
        assets.extend([package, sidecar])
    return assets


def publish(product):
    commit = os.environ["GITHUB_SHA"]
    channel = os.environ["PC_MANAGER_CHANNEL"]
    tag = os.environ["PRODUCT_TAG"]
    directory = Path("packages")
    if product == "ha":
        assets = [verify_package(Path.cwd(), directory, channel, tag, commit)]
    else:
        assets = validate(directory, product, channel, commit, tag)
        # HACS can choose any repository release. Always provide its fixed ZIP asset.
        assets.append(package(Path.cwd(), directory, channel, companion=True))
    checksums = Path("packages/SHA256SUMS.txt")
    with checksums.open("w", encoding="utf-8") as file:
        for asset in assets:
            with asset.open("rb") as stream:
                file.write(hashlib.file_digest(stream, "sha256").hexdigest() + "  " + asset.name + "\n")
    options = ["--latest" if channel == "stable" and product == "desktop" else "--latest=false"]
    if channel == "nightly":
        options.append("--prerelease")
    elif product != "ha":
        options.append("--verify-tag")
    name = "Home Assistant" if product == "ha" else product.title()
    title = f"Koba PC Manager · {name} · {channel.title()} {tag.rsplit('-', 1)[-1]}"
    subprocess.run(["gh", "release", "create", tag, *assets, checksums, *options, "--target", commit,
                    "--title", title, "--notes", f"Source commit: {commit}"], check=True)


if __name__ == "__main__":
    publish(sys.argv[1])
