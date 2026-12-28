"""Exercise versioning against isolated real Git histories."""
import hashlib
import importlib.util
import json
import zipfile
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("git_version", Path(__file__).parents[1] / "tools/git-version.py")
versioning = importlib.util.module_from_spec(spec)
spec.loader.exec_module(versioning)


class GitVersionTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="pc-manager-version-")
        self.addCleanup(self.directory.cleanup)
        self.source = Path(self.directory.name)
        self.git("init", "-q")
        self.git("config", "user.name", "Version Test")
        self.git("config", "user.email", "version-test@example.invalid")
        self.git("config", "core.autocrlf", "false")
        (self.source / "src").mkdir()
        (self.source / "src/source.txt").write_text("initial\n", encoding="utf-8")
        self.git("add", ".")
        self.git("commit", "-qm", "initial")
        self.git("tag", "v1.2.3-alpha.7")

    def git(self, *arguments):
        return subprocess.check_output(["git", "-C", str(self.source), *arguments]).decode().strip()

    def identity(self):
        return versioning.resolve(self.source)["identity"]

    def test_clean_tag_and_repeat(self):
        identity = self.identity()
        self.assertEqual(identity["displayVersion"], "1.2.3")
        self.assertEqual(identity["build"], "g" + self.git("rev-parse", "HEAD"))
        self.assertFalse(identity["dirty"])
        self.assertEqual(identity["packageSuffix"], "")
        self.assertEqual(identity, self.identity())

    def test_commit_advances_patch_and_tagging_preserves_identity(self):
        (self.source / "src/source.txt").write_text("next\n", encoding="utf-8")
        self.git("commit", "-qam", "next")
        before = self.identity()
        self.assertEqual(before["displayVersion"], "1.2.4")
        self.git("tag", before["releaseTag"])
        after = self.identity()
        for key in ("version", "build", "displayVersion", "releaseTag", "sequence"):
            self.assertEqual(before[key], after[key])

    def test_dirty_state_staging_and_untracked_changes(self):
        clean = self.identity()
        (self.source / "src/source.txt").write_text("edited\n", encoding="utf-8")
        edited = self.identity()
        self.assertNotEqual(edited["build"], clean["build"])
        self.assertLessEqual(len(edited["build"]), 96)
        self.assertRegex(edited["packageSuffix"], r"^-dirty-[0-9a-f]{12}$")
        self.git("add", ".")
        self.assertEqual(edited["build"], self.identity()["build"])
        self.assertEqual(edited["packageSuffix"], self.identity()["packageSuffix"])
        (self.source / "new.rs").write_text("new", encoding="utf-8")
        first = self.identity()
        (self.source / "new.rs").write_text("changed", encoding="utf-8")
        changed = self.identity()
        self.assertNotEqual(first["build"], changed["build"])
        self.assertNotEqual(first["packageSuffix"], changed["packageSuffix"])

    def test_local_package_name_includes_commit_and_content_identity(self):
        (self.source / "src/source.txt").write_text("edited\n", encoding="utf-8")
        before = self.identity()
        self.git("commit", "--allow-empty", "-qm", "new base")
        after = self.identity()
        self.assertNotEqual(before["packageSuffix"], after["packageSuffix"])
        self.assertEqual(after["packageSuffix"], self.identity()["packageSuffix"])

    def test_staging_new_files_and_rename_preserves_identity(self):
        (self.source / "new.rs").write_text("new\n", encoding="utf-8")
        before = self.identity()["build"]
        self.git("add", ".")
        self.assertEqual(before, self.identity()["build"])
        (self.source / "src/source.txt").rename(self.source / "renamed.txt")
        renamed = self.identity()["build"]
        self.git("add", "-A")
        self.assertEqual(renamed, self.identity()["build"])

    def test_stable_tag(self):
        self.git("tag", "-d", "v1.2.3-alpha.7")
        self.git("tag", "v2.0.0")
        self.assertEqual(self.identity()["displayVersion"], "2.0.0")
        self.assertEqual(self.identity()["channel"], "stable")

    def commit_files(self, *files):
        for name in files:
            path = self.source / name
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("a", encoding="utf-8") as file:
                file.write("content\n")
        self.git("add", ".")
        self.git("commit", "-qm", "change")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

    def versions(self):
        return [versioning.resolve(self.source, component)["identity"]["version"]
                for component in ("desktop", "android", "ha")]

    def test_independent_releases_and_shared_protocol(self):
        from release_plan import plan
        self.commit_files("tools/component_versions.py", "docs/note.md")
        self.assertEqual(self.versions(), ["1.2.3"] * 3)
        base = self.git("rev-parse", "HEAD")
        self.commit_files("custom_components/pc_manager/manifest.json")
        self.assertEqual(self.versions(), ["1.2.3", "1.2.3", "1.2.4"])
        self.assertEqual(plan(self.source, "push", "refs/heads/main", base), ("nightly", {"ha"}))
        self.commit_files("src/processes/android/mobile.rs", "packaging/android/icon.png")
        self.assertEqual(self.versions(), ["1.2.3", "1.2.4", "1.2.4"])
        self.assertEqual(plan(self.source, "push", "refs/heads/main", base)[1], {"android", "ha"})
        self.commit_files("src/infrastructure/phone_protocol/wire.rs")
        self.assertEqual(self.versions(), ["1.2.4", "1.2.5", "1.2.4"])
        self.git("tag", "v1.2.4")
        self.assertEqual(self.versions(), ["1.2.4", "1.2.5", "1.2.4"])
        self.git("tag", "android-v1.2.5")
        self.assertEqual(plan(self.source, "push", "refs/tags/android-v1.2.5", ""), ("stable", {"android"}))
        self.commit_files("src/processes/manager/main.rs")
        self.assertEqual(self.versions(), ["1.2.5", "1.2.5", "1.2.4"])
        self.git("tag", "android-v1.2.6")
        with self.assertRaisesRegex(ValueError, "No android changes"):
            plan(self.source, "push", "refs/tags/android-v1.2.6", "")

    def test_dependency_changes_only_bump_consumers(self):
        lock = self.source / "Cargo.lock"
        for version in ("1", "2"):
            lock.write_text(f'[[package]]\nname="pc-manager-android"\nversion="0"\n'
                            f'dependencies=["ui"]\n[[package]]\nname="ui"\nversion="{version}"\n')
            self.commit_files("tools/component_versions.py")
        self.assertEqual(self.versions(), ["1.2.3", "1.2.5", "1.2.3"])

    def test_dispatch_cannot_promote_a_tag(self):
        from release_plan import plan
        self.assertEqual(plan(self.source, "workflow_dispatch", "refs/heads/main", "", "ha"),
                         ("nightly", {"ha"}))
        with self.assertRaisesRegex(ValueError, "Manual Nightly"):
            plan(self.source, "workflow_dispatch", "refs/tags/v1.2.3", "", "ha")

    def test_workspace_changes_only_bump_consumers(self):
        from component_versions import changed_between
        (self.source / "Cargo.lock").write_text(
            '[[package]]\nname="pc-manager-android"\nversion="0"\ndependencies=["ui"]\n'
            '[[package]]\nname="ui"\nversion="1"\n')
        workspace = self.source / "Cargo.toml"
        workspace.write_text('[workspace.dependencies]\nandroid_ui={package="ui",version="1"}\n')
        self.commit_files("tools/component_versions.py")
        workspace.write_text('[workspace.dependencies]\nandroid_ui={package="ui",version="1.1"}\n')
        self.commit_files()
        self.assertEqual(changed_between(self.source, "HEAD^"), {"android"})
        self.assertEqual(self.versions(), ["1.2.3", "1.2.5", "1.2.3"])

    def commit_integration(self):
        self.commit_files("tools/component_versions.py", "custom_components/pc_manager/__init__.py",
                          "custom_components/pc_manager/__pycache__/cached.pyc")
        manifest = self.source / "custom_components/pc_manager/manifest.json"
        manifest.write_text('{"domain":"pc_manager","version":"1.0.0"}')
        (self.source / "hacs.json").write_text('{"zip_release":true,"filename":"pc_manager.zip"}')
        self.commit_files()
        self.git("tag", "ha-v1.2.5")
        return manifest

    def test_ha_package_channel_and_layout(self):
        from package_ha import package, verify_package
        manifest = self.commit_integration()
        sha = self.git("rev-parse", "HEAD")
        for channel, expected in (("nightly", "1.2.5b0"), ("stable", "1.2.5")):
            output = self.source / channel
            path = package(self.source, output, channel)
            self.assertEqual(path, verify_package(self.source, output, channel, expected, sha))
            config = json.loads((self.source / "hacs.json").read_text())
            with zipfile.ZipFile(output / config["filename"]) as archive:
                self.assertEqual(set(archive.namelist()), {"manifest.json", "__init__.py"})
                self.assertEqual(json.loads(archive.read("manifest.json"))["version"], expected)
            self.assertEqual(json.loads(manifest.read_text())["version"], "1.0.0")
            for tag, commit in ((expected, "0"*40), ("9.9.9", sha)):
                with self.assertRaises(ValueError):
                    verify_package(self.source, output, channel, tag, commit)
            path.write_bytes(b"corrupt")
            with self.assertRaises(ValueError):
                verify_package(self.source, output, channel, expected, sha)

    def test_ha_companion_tracks_channel_without_promoting_nightly_to_stable(self):
        from package_ha import package
        self.commit_integration()
        self.commit_files("custom_components/pc_manager/new_feature.py")
        self.git("tag", "1.2.6b0")
        self.commit_files("src/processes/android/main.rs")
        self.assertEqual(self.versions(), ["1.2.3", "1.2.4", "1.2.6"])
        for channel, expected in (("nightly", "1.2.6b0"), ("stable", "1.2.5")):
            path = package(self.source, self.source / channel, channel, companion=True)
            with zipfile.ZipFile(path) as archive:
                self.assertEqual("new_feature.py" in archive.namelist(), channel == "nightly")
                self.assertEqual(json.loads(archive.read("manifest.json"))["version"], expected)

    def test_only_verified_assets_can_be_released(self):
        from publish_product import validate
        identity = versioning.resolve(self.source, "android", "nightly")["identity"]
        apk = self.source / "example.apk"
        apk.write_bytes(b"test")
        identity.update(androidPackage="com.kobaproduction.pcmanager.nightly", abi=["arm64-v8a", "x86_64"],
                        artifactSha256=hashlib.sha256(apk.read_bytes()).hexdigest())
        sidecar = self.source / "example.apk.identity.json"
        arguments = (self.source, "android", "nightly", identity["commit"], identity["releaseTag"])
        sidecar.write_text(json.dumps(identity))
        self.assertEqual(validate(*arguments), [apk, sidecar])
        for invalid in ({"dirty": True}, {"channel": "stable"}, {"abi": ["x86_64"]},
                        {"artifactSha256": "0"*64}, {"component": "desktop"}):
            sidecar.write_text(json.dumps({**identity, **invalid}))
            with self.assertRaises(ValueError):
                validate(*arguments)

    def test_merge_counts_once_even_with_multiple_commits(self):
        self.commit_files("tools/component_versions.py")
        branch = self.git("branch", "--show-current")
        self.git("switch", "-qc", "feature")
        self.commit_files("src/processes/android/example.rs")
        self.commit_files("src/processes/android/other.rs")
        self.git("switch", "-q", branch)
        self.git("merge", "--no-ff", "-qm", "merge", "feature")
        self.assertEqual(self.versions(), ["1.2.3", "1.2.4", "1.2.3"])

    def test_missing_tag_fails(self):
        self.git("tag", "-d", "v1.2.3-alpha.7")
        with self.assertRaises(subprocess.CalledProcessError):
            self.identity()

    def test_shallow_history_fails(self):
        clone = self.source / 'shallow'
        subprocess.check_call(['git', 'clone', '-q', '--depth', '1', '--no-local', str(self.source), str(clone)])
        with self.assertRaises(ValueError):
            versioning.resolve(clone)


if __name__ == "__main__":
    unittest.main()
