#!/usr/bin/env python3
"""Deterministic CycloneDX 1.5 JSON SBOM generator for RunnerMesh (v1.4).

Pure Python stdlib (zero network, zero external dependencies, zero secrets).
Reads the 4 Rust `Cargo.lock` files and `desktop/package-lock.json` to emit a
sorted, reproducible CycloneDX 1.5 BOM JSON file suitable for release attachment.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

CARGO_LOCK_PATHS = [
    "Cargo.lock",
    "crates/protocol/Cargo.lock",
    "hub/Cargo.lock",
    "desktop/src-tauri/Cargo.lock",
]

NPM_LOCK_PATH = "desktop/package-lock.json"

PKG_BLOCK_RE = re.compile(
    r'\[\[package\]\]\s*\n(.*?)(?=\n\[\[package\]\]|\Z)', re.DOTALL
)
NAME_RE = re.compile(r'^name\s*=\s*"([^"]+)"', re.MULTILINE)
VER_RE = re.compile(r'^version\s*=\s*"([^"]+)"', re.MULTILINE)
SRC_RE = re.compile(r'^source\s*=\s*"([^"]+)"', re.MULTILINE)


def parse_cargo_lock(path: Path) -> list[dict[str, str]]:
    if not path.is_file():
        return []
    text = path.read_text(encoding="utf-8")
    comps: list[dict[str, str]] = []
    for match in PKG_BLOCK_RE.finditer(text):
        block = match.group(1)
        nm = NAME_RE.search(block)
        vr = VER_RE.search(block)
        if not nm or not vr:
            continue
        name = nm.group(1)
        version = vr.group(1)
        src = SRC_RE.search(block)
        # Skip workspace-local crates (no external registry source) from external deps list
        if not src:
            continue
        comps.append(
            {
                "type": "library",
                "name": name,
                "version": version,
                "purl": f"pkg:cargo/{name}@{version}",
            }
        )
    return comps


def parse_npm_lock(path: Path) -> list[dict[str, str]]:
    if not path.is_file():
        return []
    data = json.loads(path.read_text(encoding="utf-8"))
    packages = data.get("packages", {})
    comps: list[dict[str, str]] = []
    for key, meta in packages.items():
        if not key or not isinstance(meta, dict):
            continue
        version = meta.get("version")
        if not version:
            continue
        # Strip leading `node_modules/` segments cleanly
        parts = key.split("node_modules/")
        pkg_name = parts[-1]
        if not pkg_name:
            continue
        comps.append(
            {
                "type": "library",
                "name": pkg_name,
                "version": str(version),
                "purl": f"pkg:npm/{pkg_name}@{version}",
            }
        )
    return comps


def build_cyclonedx_sbom(repo_root: Path, version: str, commit: str) -> dict[str, object]:
    seen: dict[str, dict[str, str]] = {}
    for rel in CARGO_LOCK_PATHS:
        for comp in parse_cargo_lock(repo_root / rel):
            seen[comp["purl"]] = comp
    for comp in parse_npm_lock(repo_root / NPM_LOCK_PATH):
        seen[comp["purl"]] = comp

    components = [seen[k] for k in sorted(seen.keys())]
    digest = hashlib.sha256(f"runnermesh:{version}:{commit}".encode("utf-8")).hexdigest()
    serial = f"urn:uuid:{digest[0:8]}-{digest[8:12]}-5{digest[13:16]}-8{digest[17:20]}-{digest[20:32]}"

    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "serialNumber": serial,
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "name": "runnermesh",
                "version": version,
                "purl": f"pkg:github/jerry-devlab/runnermesh@{commit}",
                "licenses": [{"license": {"id": "MIT"}}],
            }
        },
        "components": components,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Generate RunnerMesh CycloneDX 1.5 SBOM")
    parser.add_argument("--repo-root", default=".", help="Repository root directory")
    parser.add_argument("--version", required=True, help="Release SemVer version")
    parser.add_argument("--commit", required=True, help="40-char git commit SHA")
    parser.add_argument("--output", required=True, help="Output JSON file path")
    args = parser.parse_args(argv)

    repo_root = Path(args.repo_root).resolve()
    sbom = build_cyclonedx_sbom(repo_root, args.version, args.commit)
    out_path = Path(args.output)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(sbom, indent=2, sort_keys=False) + "\n", encoding="utf-8")
    print(f"SBOM_GENERATED=PASS COMPONENTS={len(sbom['components'])} OUTPUT={out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
