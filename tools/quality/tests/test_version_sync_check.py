import json
import shutil
import tempfile
import unittest
from pathlib import Path

from tools.quality.version_sync_check import check_version_consistency
from tools.release.generate_sbom import build_cyclonedx_sbom

REPO_ROOT = Path(__file__).resolve().parents[3]


class VersionSyncAndSbomTests(unittest.TestCase):
    def test_repo_manifests_are_version_synchronized(self) -> None:
        expected, errors = check_version_consistency(REPO_ROOT)
        self.assertTrue(expected, "expected non-empty SemVer version")
        self.assertEqual(errors, [], f"version drift detected: {errors}")

    def test_detects_manifest_version_drift_fail_closed(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = [
                "Cargo.toml",
                "crates/protocol/Cargo.toml",
                "hub/Cargo.toml",
                "desktop/src-tauri/Cargo.toml",
                "desktop/src-tauri/tauri.conf.json",
                "packaging/windows/Install.cmd",
                "packaging/windows/README-FIRST-USE.md",
                "packaging/macos-node/README-MACOS-NODE.md",
                ".github/workflows/ci.yml",
                ".github/workflows/macos-node.yml",
            ]
            for rel in files:
                dst = root / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(REPO_ROOT / rel, dst)

            expected, errors = check_version_consistency(root)
            self.assertEqual(errors, [])
            guide = root / "packaging/windows/README-FIRST-USE.md"
            original = guide.read_text(encoding="utf-8")
            archive = f"runnermesh-{expected}-windows-x64.zip"
            guide.write_text(
                original.replace(archive, "runnermesh-99.0.0-windows-x64.zip", 1),
                encoding="utf-8",
            )
            _, errors = check_version_consistency(root)
            self.assertTrue(any("README-FIRST-USE.md" in e for e in errors), errors)
            guide.write_text(original, encoding="utf-8")

            # Introduce drift in hub/Cargo.toml
            hub_toml = root / "hub/Cargo.toml"
            hub_toml.write_text(
                hub_toml.read_text(encoding="utf-8").replace('version = "', 'version = "99.', 1),
                encoding="utf-8",
            )
            _, errors = check_version_consistency(root)
            self.assertTrue(
                any("hub/Cargo.toml" in e for e in errors),
                f"expected drift error for hub/Cargo.toml, got {errors}",
            )

    def test_cyclonedx_sbom_generator_is_deterministic_and_secret_free(self) -> None:
        ver, errors = check_version_consistency(REPO_ROOT)
        self.assertEqual(errors, [])
        commit = "a" * 40
        sbom1 = build_cyclonedx_sbom(REPO_ROOT, ver, commit)
        sbom2 = build_cyclonedx_sbom(REPO_ROOT, ver, commit)
        self.assertEqual(sbom1, sbom2)
        self.assertEqual(sbom1["bomFormat"], "CycloneDX")
        self.assertEqual(sbom1["specVersion"], "1.5")
        comps = sbom1["components"]
        self.assertIsInstance(comps, list)
        self.assertGreater(len(comps), 20)
        rendered = json.dumps(sbom1)
        self.assertNotIn("ghp_", rendered)
        self.assertNotIn("rmm_", rendered)


if __name__ == "__main__":
    unittest.main()
