"""Exercise the dependency policy on small Cargo metadata fixtures."""
from pathlib import Path
import tempfile
import unittest

import rust_architecture as policy


class ArchitectureTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.packages = {
            name: {
                "name": name,
                "manifest_path": str(self.root / "src" / location / "Cargo.toml"),
                "dependencies": [],
            }
            for name, (location, _) in policy.LAYERS.items()
        }
        self.config = self.root / "clippy.toml"
        self.config.write_text((Path(policy.__file__).parents[1] / "clippy.toml").read_text("utf-8"),
                               encoding="utf-8")

    def errors(self):
        return list(policy.violations(self.root, self.packages.values()))

    def test_domain_rejects_platform_specific_build_and_test_dependencies(self):
        for kind in ("build", "dev", None):
            with self.subTest(kind=kind):
                dep = {"name": "windows", "kind": kind, "target": "cfg(windows)", "rename": "platform"}
                self.packages["domain"]["dependencies"] = [dep]
                self.assertIn("domain -> windows", self.errors()[0])

    def test_inner_use_cases_cannot_import_persistence_or_transport(self):
        for dep in [{"name": "serde"}, {"name": policy.IPC, "path": "src/ipc"}]:
            with self.subTest(dep=dep):
                self.packages["application"]["dependencies"] = [dep]
                self.assertIn("application ->", self.errors()[0])

    def test_local_crate_cannot_be_substituted(self):
        dep = {"name": "domain", "path": str(self.root / "src/domain")}
        self.packages["application"]["dependencies"] = [dep]
        self.assertEqual(self.errors(), [])
        dep["path"] = str(self.root / "substitute")
        self.assertIn("noncanonical", self.errors()[0])

    def test_configuration_cannot_silently_lose_a_limit(self):
        self.config.write_text("cognitive-complexity-threshold = 16\n", encoding="utf-8")
        self.assertEqual(len(self.errors()), len(policy.THRESHOLDS))


if __name__ == "__main__":
    unittest.main()
