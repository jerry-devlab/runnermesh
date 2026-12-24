# RunnerMesh Headless Linux Node `0.7.0-rc.1` (Linux x64 Preview)

Pure headless Linux Node Agent (`runnermesh-agent` + `runnermesh` CLI) for **Cloud / Dedicated Linux CI Servers (`linux-server`)** and **standalone WSL2 Linux instances (`linux-wsl2`)** — zero GUI, zero OpenSSL ABI coupling (pure-Rust `rustls`), and strict non-destructive worker safety.

## Bundle Contents

- `runnermesh-agent` — Headless Linux Node Agent (UDS IPC + `SO_PEERCRED`, `/proc` runner observer, `cgroup v2` + `nice` resource control, co-location pressure guard, outbound `rustls` Mesh connector).
- `runnermesh` — Cross-platform CLI communicating over local Unix Domain Socket (`--socket`) or Hub HTTPS API.
- `runnermesh-node.service` — Hardened systemd service unit (`Delegate=cpu memory`, `UMask=0077`, `LoadCredential` ready).
- `runnermesh-runners.slice` — Delegated cgroup v2 accounting slice (`CPUAccounting=yes`, `MemoryAccounting=yes`, zero `MemoryMax`).
- `config.example.json` — Safe default `linux-server` configuration (`mesh.enabled = false`, `resource_policy.enabled = false`).
- `README-LINUX-NODE.md` — This guide.

Outer release distribution also includes `SHA256SUMS` and `runnermesh-node-0.7.0-rc.1-linux-x64.provenance.json`.

## 1. Verify Checksum & Provenance

```bash
sha256sum -c SHA256SUMS
cat runnermesh-node-0.7.0-rc.1-linux-x64.provenance.json
```

## 2. Cloud / Dedicated Linux Server Setup (`systemd` or `native-files-v1`)

1. Create a dedicated non-root account (`runnermesh-node`) matching your official GitHub Runner execution UID if you want local cgroup v2 enforcement (cross-UID external runners degrade honestly to `OBSERVE_ONLY`).
2. Install binaries to `/usr/local/bin/runnermesh-agent` and `/usr/local/bin/runnermesh` (`0755`).
3. Install `runnermesh-runners.slice` and `runnermesh-node.service` into `/etc/systemd/system/`.
4. Copy `config.example.json` to `/var/lib/runnermesh-agent/agent.json` (`0600`, owned by `runnermesh-node:runnermesh-node`) so `ProtectSystem=strict` keeps `/etc` read-only while `mesh register`, `mesh enable`, `mode`, and `zen` persist state safely under `StateDirectory=/var/lib/runnermesh-agent`.
5. Start the service:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now runnermesh-node.service
sudo -u runnermesh-node runnermesh --socket /run/runnermesh-agent/agent.sock status --json
```

6. Enroll with your Headless Hub (zero plaintext tokens in argv/config):

```bash
# Step A: generate opaque node_id and copy the printed Hub admin provision command
sudo -u runnermesh-node runnermesh --socket /run/runnermesh-agent/agent.sock mesh init-identity --alias cloud-linux-01

# Step B: pipe the one-time rmb_ bootstrap token via stdin (stored in 0700/0600 vault)
printf '%s\n' "$BOOTSTRAP_TOKEN" | sudo -u runnermesh-node \
  RUNNERMESH_CREDENTIAL_DIR=/var/lib/runnermesh-agent/credentials \
  runnermesh --socket /run/runnermesh-agent/agent.sock \
  mesh register --hub-url https://hub.example:8443 --alias cloud-linux-01 --bootstrap-stdin

# Step C: explicitly enable outbound Mesh publishing when ready
sudo -u runnermesh-node runnermesh --socket /run/runnermesh-agent/agent.sock mesh enable
```

## 3. Standalone WSL2 Setup (systemd or non-systemd)

- **With WSL2 `systemd=true`**: install a user-level systemd unit (`systemctl --user`) or run `runnermesh-agent --node-profile linux-wsl2`.
- **Without systemd**: start `runnermesh-agent --node-profile linux-wsl2` in your user session; default IPC socket resolves to `$XDG_RUNTIME_DIR/runnermesh/agent.sock` (fallback `$HOME/.local/state/runnermesh/agent.sock`) with `0700`/`0600` permissions and `SO_PEERCRED` verification.
- When WSL2 lacks cgroup v2 delegation, RunnerMesh degrades truthfully to `nice`-only (`PARTIALLY_ENFORCED`) or `OBSERVE_ONLY` (`cgroup-delegation-missing` / `cgroup-v2-unavailable`).

## 4. Security Boundaries

- **Public-fork PR safety**: Persistent cloud Linux servers and personal workstations MUST NOT execute arbitrary untrusted public-fork PR code by default; keep public PR CI on GitHub-hosted runners.
- **Zero destructive worker termination**: RunnerMesh NEVER sets `memory.max` OOM hard limits and NEVER sends `SIGKILL` to active `Runner.Worker` processes.
- **Credential custody**: Vault directories MUST be `0700` and credential files `0600`/`0400` owned by the running UID (or provisioned via systemd `LoadCredential`). Symlinks or group/world-readable files are refused fail-closed.
