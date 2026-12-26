# RunnerMesh macOS Apple Silicon (ARM64) Headless Node (`v1.2`)

This bundle provides the headless `runnermesh-agent` and `runnermesh` CLI for **macOS Apple Silicon (`aarch64-apple-darwin`)** workstations and Mac mini / Mac Studio build nodes.

## Honest Capabilities & Boundaries

- **Standard-user execution (zero root)**: runs inside your normal macOS user session (`LaunchAgent` or foreground shell).
- **Zero OpenSSL ABI dependency**: uses pure-Rust `rustls` HTTPS for both RunnerMesh Hub communication and GitHub `runnermesh-admit` admission control.
- **IPC security**: Unix Domain Socket (`0700`/`0600`) authenticated via `getpeereid()` matching your exact effective UID.
- **Credential security**: protected `0700`/`0600` non-symlink credential store under `~/.local/state/runnermesh/credentials` (or `$XDG_STATE_HOME/runnermesh/credentials`; never prints or logs raw tokens).
- **Read-only host probes**: `getloadavg()`, `hw.memsize` / `vm_stat`, AC/Battery power via `pmset -g batt`, and read-only `ps` + `.runner` runner process observation.
- **Resource coexistence**: supports non-destructive POSIX `nice`/`setpriority` priority lowering on same-UID `Runner.Worker` processes without ever killing active CI jobs. Hard OS-level CPU percentage caps are honestly reported as `UNSUPPORTED` on macOS (unlike Windows Job Objects and Linux cgroup v2).
- **Unsigned binary notice**: release binaries are currently not Apple Developer notarized. After verifying `SHA256SUMS` against the official GitHub Release, remove the macOS quarantine attribute only if you trust the verified artifact (`xattr -d com.apple.quarantine ./runnermesh-agent ./runnermesh`).

## Quick Install (User Session)

```bash
# 1. Verify archive integrity first
shasum -a 256 -c SHA256SUMS

# 2. Install binaries & default config
mkdir -p ~/.local/bin ~/.config/runnermesh ~/.local/state/runnermesh
tar -xzf runnermesh-node-1.2.0-macos-arm64.tar.gz
install -m 0755 runnermesh-agent runnermesh ~/.local/bin/
cp -n config.example.json ~/.config/runnermesh/agent.json

# 3. Smoke-check version
~/.local/bin/runnermesh-agent --version
~/.local/bin/runnermesh --version

# 4. Install optional LaunchAgent (substitute your $HOME)
mkdir -p ~/Library/LaunchAgents
sed "s|@@HOME@@|$HOME|g" com.runnermesh.agent.plist > ~/Library/LaunchAgents/com.runnermesh.agent.plist
launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/com.runnermesh.agent.plist

# 5. Verify status & guided runner onboarding
~/.local/bin/runnermesh status --json
~/.local/bin/runnermesh runners onboarding
```

## Optional Mesh Enrollment (Zero Plaintext CLI Args)

```bash
printf '%s\n' '<ONE_TIME_RMB_TOKEN>' | ~/.local/bin/runnermesh mesh register \
  --hub-url https://hub.example.internal \
  --alias mac-build-01
```

## Clean Uninstall / Rollback

```bash
launchctl bootout "gui/$(id -u)/com.runnermesh.agent" 2>/dev/null || true
rm -f ~/Library/LaunchAgents/com.runnermesh.agent.plist
rm -f ~/.local/bin/runnermesh-agent ~/.local/bin/runnermesh
```
