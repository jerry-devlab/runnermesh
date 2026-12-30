#!/usr/bin/env python3
"""Single-source build-version consistency gate for RunnerMesh (v1.4).

Verifies that every Rust manifest, Tauri config, installer script, packaging doc,
and active CI packaging workflow declares the exact same SemVer build version as
root `Cargo.toml`. Fails closed on any drift or missing file.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$")
CARGO_PKG_VER_RE = re.compile(
    r"(?ms)^\[package\]\s+.*?^version\s*=\s*\"([^\"]+)\""
)
INSTALL_CMD_VER_RE = re.compile(r'(?m)^set\s+"RM_VERSION=([^"]+)"')
MACOS_README_TAR_RE = re.compile(r"runnermesh-node-([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)-macos-arm64\.tar\.gz")
CI_WIN_ARCHIVE_RE = re.compile(r"runnermesh-([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)-windows-x64\.zip")
CI_WIN_DIST_ARCHIVE_RE = re.compile(r"runnermesh-desktop-([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)-windows-x64-dist\.zip")
CI_HUB_ARCHIVE_RE = re.compile(r"runnermesh-hub-([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)-linux-x64\.tar\.gz")
CI_NODE_ARCHIVE_RE = re.compile(r"runnermesh-node-([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)-linux-x64\.tar\.gz")
CI_HUB_ARM64_ARCHIVE_RE = re.compile(r"runnermesh-hub-([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)-linux-arm64\.tar\.gz")
CI_NODE_ARM64_ARCHIVE_RE = re.compile(r"runnermesh-node-([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)-linux-arm64\.tar\.gz")
CI_MAC_ARCHIVE_RE = re.compile(r"runnermesh-node-([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)-macos-arm64\.tar\.gz")


def _extract_cargo_version(path: Path) -> str:
    text = path.read_text(encoding="utf-8")
    m = CARGO_PKG_VER_RE.search(text)
    if not m:
        raise ValueError(f"missing [package] version in {path}")
    return m.group(1).strip()


def _extract_unique_regex_version(path: Path, pattern: re.Pattern[str], label: str) -> str:
    text = path.read_text(encoding="utf-8")
    found = sorted(set(pattern.findall(text)))
    if not found:
        raise ValueError(f"missing {label} version in {path}")
    if len(found) > 1:
        raise ValueError(f"conflicting {label} versions in {path}: {found}")
    return found[0]


def check_version_consistency(repo_root: Path) -> tuple[str, list[str]]:
    """Returns `(expected_version, errors)` across all tracked build manifests."""
    errors: list[str] = []
    root_cargo = repo_root / "Cargo.toml"
    if not root_cargo.is_file():
        return ("", [f"missing root manifest: {root_cargo}"])

    expected = _extract_cargo_version(root_cargo)
    if not SEMVER_RE.match(expected):
        errors.append(f"root Cargo.toml version is not valid SemVer: {expected!r}")

    cargo_files = [
        "crates/protocol/Cargo.toml",
        "hub/Cargo.toml",
        "desktop/src-tauri/Cargo.toml",
    ]
    for rel in cargo_files:
        p = repo_root / rel
        if not p.is_file():
            errors.append(f"missing manifest: {rel}")
            continue
        actual = _extract_cargo_version(p)
        if actual != expected:
            errors.append(f"{rel}: version={actual} != root {expected}")

    tauri_conf = repo_root / "desktop/src-tauri/tauri.conf.json"
    if not tauri_conf.is_file():
        errors.append("missing desktop/src-tauri/tauri.conf.json")
    else:
        data = json.loads(tauri_conf.read_text(encoding="utf-8"))
        actual = str(data.get("version", ""))
        if actual != expected:
            errors.append(f"desktop/src-tauri/tauri.conf.json: version={actual} != root {expected}")

    regex_checks = [
        ("packaging/windows/Install.cmd", INSTALL_CMD_VER_RE, "RM_VERSION"),
        ("packaging/windows/README-FIRST-USE.md", CI_WIN_ARCHIVE_RE, "Windows guide archive"),
        ("packaging/macos-node/README-MACOS-NODE.md", MACOS_README_TAR_RE, "macos tarball"),
        (".github/workflows/ci.yml", CI_WIN_ARCHIVE_RE, "ci.yml windows archive"),
        (".github/workflows/ci.yml", CI_WIN_DIST_ARCHIVE_RE, "ci.yml windows dist archive"),
        (".github/workflows/ci.yml", CI_HUB_ARCHIVE_RE, "ci.yml linux x64 hub archive"),
        (".github/workflows/ci.yml", CI_NODE_ARCHIVE_RE, "ci.yml linux x64 node archive"),
        (".github/workflows/ci.yml", CI_HUB_ARM64_ARCHIVE_RE, "ci.yml linux arm64 hub archive"),
        (".github/workflows/ci.yml", CI_NODE_ARM64_ARCHIVE_RE, "ci.yml linux arm64 node archive"),
        (".github/workflows/macos-node.yml", CI_MAC_ARCHIVE_RE, "macos-node.yml archive"),
    ]
    for rel, pattern, label in regex_checks:
        p = repo_root / rel
        if not p.is_file():
            errors.append(f"missing file: {rel}")
            continue
        try:
            actual = _extract_unique_regex_version(p, pattern, label)
            if actual != expected:
                errors.append(f"{rel} ({label}): version={actual} != root {expected}")
        except ValueError as exc:
            errors.append(str(exc))

    return expected, errors


def main(argv: list[str] | None = None) -> int:
    args = argv if argv is not None else sys.argv[1:]
    repo_root = Path(args[0]).resolve() if args else Path.cwd().resolve()
    expected, errors = check_version_consistency(repo_root)
    if errors:
        print(f"VERSION_SYNC_CHECK=FAIL EXPECTED={expected}", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1
    print(f"VERSION_SYNC_CHECK=PASS VERSION={expected}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
