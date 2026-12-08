# LRM-D4 paired RC packaging

## Contract

- One accepted commit builds Agent/CLI bins, Desktop, and `runnermesh-package`
  on GitHub-hosted Windows.
- `create` may take an optional absolute Desktop binary. When present, the
  immutable archive includes `runnermesh-desktop.exe` beside the existing
  Agent/CLI members.
- Legacy three-member archives remain verify/extract compatible for rollback
  and installed-reference upgrades.
- `PRODUCTION_MUTATION=false` for ordinary PR CI. Live install/autostart still
  requires an Owner window.

## Evidence in this Goal

- Unit: `paired_desktop_member_creates_verifies_and_extracts`.
- Hosted Windows CI builds the Desktop frontend + release binary and creates
  the paired `0.2.0-rc.3` zip, then verifies exact provenance (`version`,
  `commit`, `channel`, `target`) against the same-build operator helper.
