"""Validate and publish a single immutable desktop or Android release from CI."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

from component_versions import release_tag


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
    assets = validate(Path("packages"), product, channel, commit, tag)
    checksums = Path("packages/SHA256SUMS.txt")
    with checksums.open("w", encoding="utf-8") as file:
        for asset in assets:
            with asset.open("rb") as stream:
                file.write(hashlib.file_digest(stream, "sha256").hexdigest() + "  " + asset.name + "\n")
    options = ["--verify-tag"] if channel == "stable" else ["--prerelease", "--latest=false"]
    if channel == "stable":
        options.append("--latest" if product == "desktop" else "--latest=false")
    title = f"Koba PC Manager · {product.title()} · {channel.title()} {tag.rsplit('-', 1)[-1]}"
    subprocess.run(["gh", "release", "create", tag, *assets, checksums, *options, "--target", commit,
                    "--title", title, "--notes", f"Source commit: {commit}"], check=True)


if __name__ == "__main__":
    publish(sys.argv[1])
