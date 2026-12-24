# RunnerMesh Headless Hub `1.0.0-rc.1` (Linux x64 / ARM64)

Pure server-side headless observation, opt-in bounded remote management, capacity coordination, demand elasticity, and authenticated redacted Prometheus `/metrics` Hub for RunnerMesh `v1.0`.

- **Headless only**: Zero Web Console, zero HTML/browser assets, zero Windows/Tauri dependencies.
- **Observation + bounded opt-in remote control & coordination**: Aggregates sanitized opt-in node snapshots and bounded history in SQLite (`v1 -> v4` lossless migrations), relays strictly allowlisted TTL-bounded remote management commands (`rmm_` manager scope) ONLY to nodes that explicitly opt into local consent, and evaluates deterministic supply/demand coordination hints without ever overriding local node hard safety or Zen.
- **Qualification status**: Source, CI, Linux x64 & ARM64 package builds, SQLite `v1 -> v4` migration & online-backup restore matrix, and isolated synthetic loopback tests are verified (`SOURCE_CI_PASS`). Live production upgrades and multi-device enrollment require explicit Owner admission (`LIVE_UNPROVEN`).

## Included Files

- `runnermesh-hub` — Statically-bundled SQLite Rust binary (`x86_64-unknown-linux-gnu`).
- `runnermesh-hub.service` — Hardened `systemd` unit template.
- `hub.example.json` — Default loopback configuration (`127.0.0.1:8787`, `/var/lib/runnermesh-hub`).
- `README-HUB.md` — Operator setup, TLS boundary, provisioning, backup/restore, and upgrade guide.

Outer release distribution also includes `SHA256SUMS` and `runnermesh-hub-1.0.0-rc.1-linux-x64.provenance.json`.

## 1. Verify Checksums and Provenance

```bash
sha256sum -c SHA256SUMS
cat runnermesh-hub-1.0.0-rc.1-linux-x64.provenance.json
tar -xzf runnermesh-hub-1.0.0-rc.1-linux-x64.tar.gz
./runnermesh-hub version
```

Confirm that `version`, `commit` (40-character SHA), `channel`, and `target` (`x86_64-unknown-linux-gnu`) match `runnermesh-hub-1.0.0-rc.1-linux-x64.provenance.json`.

## 2. TLS and Network Boundary

`runnermesh-hub` listens on `127.0.0.1:8787` by default.

- **Off-loopback clients require valid HTTPS/TLS.** RunnerMesh Agents, Desktop, and CLI reject plain `http://` for any non-loopback endpoint and never disable TLS certificate validation.
- Terminate TLS in front of `127.0.0.1:8787` using a standard reverse proxy (for example Caddy, nginx, or Envoy) with a valid certificate trusted by the client OS trust store.
- Do not pass tokens in query strings; `runnermesh-hub` rejects `?token=`, `?access_token=`, `?bearer=`, and `?auth=` with HTTP `400`.
- Unauthenticated `GET /api/v1/health` returns only minimal non-identifying liveness JSON (`status`, `schema_version`). All node and fleet endpoints require `Authorization: Bearer <token>`.

## 3. Install Service & Verify Health

```bash
sudo useradd --system --no-create-home --shell /usr/sbin/nologin runnermesh-hub
sudo install -m 0755 runnermesh-hub /usr/local/bin/runnermesh-hub
sudo install -d -o runnermesh-hub -g runnermesh-hub -m 0750 /etc/runnermesh-hub /var/lib/runnermesh-hub
sudo install -o runnermesh-hub -g runnermesh-hub -m 0640 hub.example.json /etc/runnermesh-hub/hub.json
sudo install -m 0644 runnermesh-hub.service /etc/systemd/system/runnermesh-hub.service
sudo systemctl daemon-reload
sudo systemctl enable --now runnermesh-hub.service
sudo -u runnermesh-hub /usr/local/bin/runnermesh-hub doctor --config /etc/runnermesh-hub/hub.json
```

## 4. Local Admin Provisioning & Revocation

Provisioning is strictly a local administrative action against the Hub SQLite store — there is no open self-registration endpoint. Tokens are displayed once on creation and stored only as SHA-256 verification hashes.

```bash
# 1. Mint a single-node, one-time, expiring bootstrap token (default 900s)
sudo -u runnermesh-hub /usr/local/bin/runnermesh-hub provision-node \
  --config /etc/runnermesh-hub/hub.json \
  --node-id node-0123456789abcdef \
  --alias workstation-a \
  --ttl-secs 900

# 2. Mint a read-only viewer token for Desktop Mesh view or CLI
sudo -u runnermesh-hub /usr/local/bin/runnermesh-hub provision-viewer \
  --config /etc/runnermesh-hub/hub.json \
  --label operator-desktop \
  --ttl-secs 2592000

# 2b. Mint an opt-in manager-control token (`rmm_`) for bounded v0.4-B remote management
sudo -u runnermesh-hub /usr/local/bin/runnermesh-hub provision-manager \
  --config /etc/runnermesh-hub/hub.json \
  --label operator-manager \
  --ttl-secs 2592000

# 3. Inspect active/revoked credential metadata (hashes and raw secrets are never printed)
sudo -u runnermesh-hub /usr/local/bin/runnermesh-hub list-tokens \
  --config /etc/runnermesh-hub/hub.json

# 4. Revoke an individual token or all credentials for one node
sudo -u runnermesh-hub /usr/local/bin/runnermesh-hub revoke-token \
  --config /etc/runnermesh-hub/hub.json \
  --token-id <token-id>

sudo -u runnermesh-hub /usr/local/bin/runnermesh-hub revoke-node \
  --config /etc/runnermesh-hub/hub.json \
  --node-id node-0123456789abcdef
```

## 5. SQLite Backup, Restore, Upgrade, and Rollback

SQLite runs in WAL mode at `<data_dir>/hub.db`.

### Online or offline backup

```bash
# Built-in consistent SQLite Online Backup API (safe under WAL, verifies integrity, zero raw secrets):
sudo -u runnermesh-hub /usr/local/bin/runnermesh-hub backup \
  --config /etc/runnermesh-hub/hub.json \
  --output /var/backups/runnermesh-hub-$(date -u +%Y%m%dT%H%M%SZ).db \
  --json

# Strictly read-only preflight status (never creates files or runs migrations):
sudo -u runnermesh-hub /usr/local/bin/runnermesh-hub status \
  --config /etc/runnermesh-hub/hub.json --json
```

### Restore and verify

```bash
sudo systemctl stop runnermesh-hub.service
sudo rm -f /var/lib/runnermesh-hub/hub.db-wal /var/lib/runnermesh-hub/hub.db-shm
sudo install -o runnermesh-hub -g runnermesh-hub -m 0640 /var/backups/<backup>.sqlite3 /var/lib/runnermesh-hub/hub.db
sudo -u runnermesh-hub /usr/local/bin/runnermesh-hub doctor --config /etc/runnermesh-hub/hub.json
sudo systemctl start runnermesh-hub.service
```

### Upgrade & Rollback

1. Verify checksums/provenance of the new tarball and keep a copy of the previous `/usr/local/bin/runnermesh-hub` binary.
2. Back up `/var/lib/runnermesh-hub/hub.db`.
3. Stop `runnermesh-hub.service`, replace `/usr/local/bin/runnermesh-hub`, run `doctor`, and start the service.
4. Rollback: stop service, restore previous binary and pre-upgrade SQLite backup, run `doctor`, and restart.

## 6. External Deployment-Manager Contract

`runnermesh-hub` is structured for standard declarative or automated Linux service deployment managers (such as JIT/JIC `native-files` lifecycle adapters; do not use ad hoc manual `/usr/local/bin` installs on managed hosts):

- **Single self-contained binary** (`runnermesh-hub`), explicit `--config <path>` and `--data-dir <path>` flags, deterministic exit codes, graceful `SIGTERM` + `SIGINT` shutdown with WAL `TRUNCATE` checkpoint, and JSON output on `version`, read-only `status`, `doctor`, and `backup`.
- **Read-only preflight vs migration**: `status` opens SQLite with `SQLITE_OPEN_READ_ONLY` and never creates files or mutates schema; `doctor` initializes/verifies schema migrations and `PRAGMA integrity_check`.
- **Bounded small-fleet retention**: defaults to `30s` heartbeat / `90s` stale / `300s` offline, `60s` history sampling, `168h` (7d) retention, `12,000` max rows per node (~3–4 MiB/node; material change bursts may hit the row cap earlier; logical pruning does not imply physical DB shrink). Periodic & read-path sweeps expire idle/offline node history while preserving last-known snapshots as explicitly `STALE`/`OFFLINE`.
- **Zero hidden global state**: all mutable state lives inside `data_dir` and all configuration in the explicit config JSON file.
- **Non-privileged runtime**: runs as an unprivileged service user listening on loopback behind any externally managed TLS proxy.
