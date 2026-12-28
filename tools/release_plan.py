"""Plan a release without mutating refs. Tags promote only the named product."""
import argparse
import os
from pathlib import Path
import re
import subprocess

from component_versions import PREFIX, changed_between, git, release_tag, version_at_head


def stable_product(source, tag):
    for component, prefix in PREFIX.items():
        match = re.fullmatch(re.escape(prefix) + r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", tag)
        if not match:
            continue
        if git(source, "rev-parse", tag + "^{commit}") != git(source, "rev-parse", "HEAD"):
            raise ValueError("Stable tag does not point to this checkout")
        subprocess.run(["git", "-C", str(source), "merge-base", "--is-ancestor",
                        "HEAD", "refs/remotes/origin/main"], check=True)
        _, distance, version = version_at_head(source, component, exclude=tag)
        wanted = tuple(map(int, match.groups()))
        current = tuple(map(int, version.split(".")))
        if not distance:
            raise ValueError(f"No {component} changes since the last stable version")
        if wanted != current and not (wanted[:2] > current[:2] and wanted[2] == 0):
            raise ValueError(f"Expected {prefix}{version} or an explicit higher series at patch zero")
        return component
    raise ValueError(f"Invalid stable tag {tag}")


def plan(source, event, ref, before, selected=None):
    if event == "push" and ref.startswith("refs/tags/"):
        return "stable", {stable_product(source, ref.removeprefix("refs/tags/"))}
    if event == "workflow_dispatch":
        if ref != "refs/heads/main" or selected not in PREFIX:
            raise ValueError("Manual Nightly requires main and a single component")
        return "nightly", {selected}
    if event == "pull_request":
        return "nightly", set(PREFIX)
    if not re.fullmatch(r"[a-f0-9]{40}", before) or before == "0" * 40:
        before = "HEAD^1"
    return "nightly", changed_between(source, before)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--before", default=os.environ.get("BEFORE", ""))
    parser.add_argument("--ref", default=os.environ.get("GITHUB_REF", "refs/heads/main"))
    parser.add_argument("--event", default=os.environ.get("GITHUB_EVENT_NAME", "push"))
    parser.add_argument("--component", default=os.environ.get("PRODUCT"))
    args = parser.parse_args()
    root = Path.cwd()
    channel, selected = plan(root, args.event, args.ref, args.before, args.component)
    outputs = {"channel": channel}
    for product in PREFIX:
        outputs[product] = str(product in selected).lower()
        if product in selected:
            _, _, version = version_at_head(root, product)
            outputs[product + "_tag"] = release_tag(product, channel, version)
    lines = "".join(f"{key}={value}\n" for key, value in outputs.items())
    print(lines, end="")
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a", encoding="utf-8") as file:
            file.write(lines)


if __name__ == "__main__":
    main()
