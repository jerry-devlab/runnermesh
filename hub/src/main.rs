//! Standalone CLI & HTTP server entrypoint for `runnermesh-hub` (v0.4-A).
//!
//! Pure headless server: no Web UI, no GUI, no Windows APIs, default loopback bind (`127.0.0.1:8787`).

use std::{env, fs, net::SocketAddr, path::PathBuf, process, sync::Arc};

use runnermesh_hub::{
    api::{build_router, HubAppState},
    db::{now_unix_ms, HubPolicyBounds, HubStore},
    webhook::{HubWebhookConfig, WebhookDispatcher},
    HUB_CHANNEL, HUB_COMMIT, HUB_TARGET, HUB_VERSION,
};
use runnermesh_protocol::MESH_PROTOCOL_SCHEMA_VERSION;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct HubFileConfig {
    #[serde(default = "default_bind")]
    bind: String,
    data_dir: PathBuf,
    #[serde(default)]
    bounds: HubPolicyBounds,
    #[serde(default)]
    webhook: Option<HubWebhookConfig>,
}

fn default_bind() -> String {
    "127.0.0.1:8787".to_owned()
}

fn print_usage() {
    eprintln!(
        "usage: runnermesh-hub <command> [options]
commands:
  serve [--bind 127.0.0.1:8787] [--data-dir <dir>] [--config <file.json>]
  version [--json]
  status (--data-dir <dir> | --config <file.json>) [--json]
  doctor (--data-dir <dir> | --config <file.json>) [--json]
  backup (--data-dir <dir> | --config <file.json>) --output <file.db> [--json]
  provision-node (--data-dir <dir> | --config <file.json>) --node-id <id> [--alias <alias>] [--ttl-secs 900] [--json]
  provision-viewer (--data-dir <dir> | --config <file.json>) --label <label> [--ttl-secs <secs>] [--json]
  provision-manager (--data-dir <dir> | --config <file.json>) --label <label> [--ttl-secs <secs>] [--json]
  revoke-token (--data-dir <dir> | --config <file.json>) --token-id <id> [--json]
  revoke-node (--data-dir <dir> | --config <file.json>) --node-id <id> [--json]
  list-tokens (--data-dir <dir> | --config <file.json>) [--json]"
    );
}

fn flag_value(args: &[String], flag: &str) -> Result<Option<String>, String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            let val = args
                .get(i + 1)
                .ok_or_else(|| format!("missing value for {flag}"))?;
            return Ok(Some(val.clone()));
        }
        i += 1;
    }
    Ok(None)
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_usage();
        process::exit(if args.is_empty() { 2 } else { 0 });
    }
    let cmd = args[0].as_str();
    let rest = &args[1..];
    let as_json = has_flag(rest, "--json");

    let result = match cmd {
        "version" => run_version(as_json),
        "status" => run_status(rest, as_json),
        "doctor" => run_doctor(rest, as_json),
        "backup" => run_backup(rest, as_json),
        "provision-node" => run_provision_node(rest, as_json),
        "provision-viewer" => run_provision_viewer(rest, as_json),
        "provision-manager" => run_provision_manager(rest, as_json),
        "revoke-token" => run_revoke_token(rest, as_json),
        "revoke-node" => run_revoke_node(rest, as_json),
        "list-tokens" => run_list_tokens(rest, as_json),
        "serve" => run_serve(rest).await,
        other => Err(format!("unknown subcommand: {other}")),
    };

    if let Err(err) = result {
        eprintln!("runnermesh-hub error: {err}");
        process::exit(1);
    }
}

fn run_version(as_json: bool) -> Result<(), String> {
    if as_json {
        println!(
            "{}",
            serde_json::json!({
                "name": "runnermesh-hub",
                "version": HUB_VERSION,
                "commit": HUB_COMMIT,
                "channel": HUB_CHANNEL,
                "target": HUB_TARGET,
                "protocol_schema_version": MESH_PROTOCOL_SCHEMA_VERSION,
            })
        );
    } else {
        println!(
            "runnermesh-hub {HUB_VERSION} (commit {HUB_COMMIT}, channel {HUB_CHANNEL}, protocol v{MESH_PROTOCOL_SCHEMA_VERSION})"
        );
    }
    Ok(())
}

fn resolve_store_config(args: &[String]) -> Result<(PathBuf, HubPolicyBounds), String> {
    if let Some(raw) = flag_value(args, "--data-dir")? {
        let p = PathBuf::from(raw);
        if !p.is_absolute() {
            return Err("--data-dir must be an absolute path".to_owned());
        }
        return Ok((p, HubPolicyBounds::default()));
    }
    if let Some(cfg_path) = flag_value(args, "--config")? {
        let raw = fs::read_to_string(&cfg_path)
            .map_err(|e| format!("failed to read --config {cfg_path}: {e}"))?;
        let parsed: HubFileConfig =
            serde_json::from_str(&raw).map_err(|e| format!("invalid --config JSON: {e}"))?;
        if !parsed.data_dir.is_absolute() {
            return Err("config data_dir must be an absolute path".to_owned());
        }
        return Ok((parsed.data_dir, parsed.bounds));
    }
    Err("missing required --data-dir <dir> or --config <file.json>".to_owned())
}

fn run_status(args: &[String], as_json: bool) -> Result<(), String> {
    let (dir, _bounds) = resolve_store_config(args)?;
    let status = HubStore::inspect_readonly(&dir).map_err(|e| e.to_string())?;
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&status).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "status read_only={} db_exists={} schema_v={:?} compatible={} nodes={} active_credentials={} history_rows={}",
            status.read_only,
            status.db_exists,
            status.schema_version,
            status.schema_compatible,
            status.registered_nodes,
            status.active_credentials,
            status.history_rows
        );
    }
    Ok(())
}

fn run_backup(args: &[String], as_json: bool) -> Result<(), String> {
    let (dir, bounds) = resolve_store_config(args)?;
    let out = flag_value(args, "--output")?
        .ok_or_else(|| "missing required --output <absolute-path>".to_owned())?;
    let store = HubStore::open(&dir, bounds).map_err(|e| e.to_string())?;
    let receipt = store
        .backup_to(&PathBuf::from(out))
        .map_err(|e| e.to_string())?;
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&receipt).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "backup ok={} path={} bytes={} integrity={} nodes={} credentials={} history_rows={}",
            receipt.ok,
            receipt.output_path,
            receipt.size_bytes,
            receipt.integrity_check,
            receipt.registered_nodes,
            receipt.active_credentials,
            receipt.history_rows
        );
    }
    Ok(())
}

fn run_doctor(args: &[String], as_json: bool) -> Result<(), String> {
    let (dir, bounds) = resolve_store_config(args)?;
    let store = HubStore::open(&dir, bounds).map_err(|e| e.to_string())?;
    let report = store.doctor().map_err(|e| e.to_string())?;
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "doctor ok={} schema_v={} integrity={} nodes={} active_credentials={} history_rows={}",
            report.ok,
            report.schema_version,
            report.integrity_check,
            report.registered_nodes,
            report.active_credentials,
            report.history_rows
        );
        for hint in &report.remediation_hints {
            println!("hint: {hint}");
        }
    }
    if !report.ok {
        return Err("hub doctor check failed".to_owned());
    }
    Ok(())
}

fn run_provision_node(args: &[String], as_json: bool) -> Result<(), String> {
    let (dir, bounds) = resolve_store_config(args)?;
    let node_id = flag_value(args, "--node-id")?
        .ok_or_else(|| "missing required --node-id <id>".to_owned())?;
    let alias = flag_value(args, "--alias")?;
    let ttl_secs: u64 = flag_value(args, "--ttl-secs")?
        .map(|s| {
            s.parse::<u64>()
                .map_err(|_| "invalid --ttl-secs".to_owned())
        })
        .transpose()?
        .unwrap_or(900);
    let store = HubStore::open(&dir, bounds).map_err(|e| e.to_string())?;
    let res = store
        .provision_node_bootstrap(&node_id, alias, ttl_secs, now_unix_ms())
        .map_err(|e| e.to_string())?;
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "provisioned single-use bootstrap token_id={} node_id={} expires_at_ms={}\nbootstrap_token={}",
            res.token_id, res.node_id, res.expires_at_ms, res.bootstrap_token
        );
    }
    Ok(())
}

fn run_provision_viewer(args: &[String], as_json: bool) -> Result<(), String> {
    let (dir, bounds) = resolve_store_config(args)?;
    let label = flag_value(args, "--label")?
        .ok_or_else(|| "missing required --label <label>".to_owned())?;
    let ttl_secs: Option<u64> = flag_value(args, "--ttl-secs")?
        .map(|s| {
            s.parse::<u64>()
                .map_err(|_| "invalid --ttl-secs".to_owned())
        })
        .transpose()?;
    let store = HubStore::open(&dir, bounds).map_err(|e| e.to_string())?;
    let res = store
        .provision_viewer(&label, ttl_secs, now_unix_ms())
        .map_err(|e| e.to_string())?;
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "provisioned viewer-read token_id={} label={}\nviewer_token={}",
            res.token_id, res.label, res.viewer_token
        );
    }
    Ok(())
}

fn run_provision_manager(args: &[String], as_json: bool) -> Result<(), String> {
    let (dir, bounds) = resolve_store_config(args)?;
    let label = flag_value(args, "--label")?
        .ok_or_else(|| "missing required --label <label>".to_owned())?;
    let ttl_secs: Option<u64> = flag_value(args, "--ttl-secs")?
        .map(|s| {
            s.parse::<u64>()
                .map_err(|_| "invalid --ttl-secs".to_owned())
        })
        .transpose()?;
    let store = HubStore::open(&dir, bounds).map_err(|e| e.to_string())?;
    let res = store
        .provision_manager(&label, ttl_secs, now_unix_ms())
        .map_err(|e| e.to_string())?;
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "provisioned manager-control token_id={} label={}\nmanager_token={}",
            res.token_id, res.label, res.manager_token
        );
    }
    Ok(())
}

fn run_revoke_token(args: &[String], as_json: bool) -> Result<(), String> {
    let (dir, bounds) = resolve_store_config(args)?;
    let token_id = flag_value(args, "--token-id")?
        .ok_or_else(|| "missing required --token-id <id>".to_owned())?;
    let store = HubStore::open(&dir, bounds).map_err(|e| e.to_string())?;
    let revoked = store
        .revoke_token(&token_id, now_unix_ms())
        .map_err(|e| e.to_string())?;
    if as_json {
        println!(
            "{}",
            serde_json::json!({ "token_id": token_id, "revoked": revoked })
        );
    } else {
        println!("token_id={token_id} revoked={revoked}");
    }
    Ok(())
}

fn run_revoke_node(args: &[String], as_json: bool) -> Result<(), String> {
    let (dir, bounds) = resolve_store_config(args)?;
    let node_id = flag_value(args, "--node-id")?
        .ok_or_else(|| "missing required --node-id <id>".to_owned())?;
    let store = HubStore::open(&dir, bounds).map_err(|e| e.to_string())?;
    let revoked = store
        .revoke_node(&node_id, now_unix_ms())
        .map_err(|e| e.to_string())?;
    if as_json {
        println!(
            "{}",
            serde_json::json!({ "node_id": node_id, "revoked": revoked })
        );
    } else {
        println!("node_id={node_id} revoked={revoked}");
    }
    Ok(())
}

fn run_list_tokens(args: &[String], as_json: bool) -> Result<(), String> {
    let (dir, bounds) = resolve_store_config(args)?;
    let store = HubStore::open(&dir, bounds).map_err(|e| e.to_string())?;
    let list = store.list_tokens().map_err(|e| e.to_string())?;
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?
        );
    } else {
        for t in list {
            println!(
                "{} scope={} node={} revoked={} used={}",
                t.token_id,
                t.scope,
                t.node_id.as_deref().unwrap_or("-"),
                t.revoked,
                t.used
            );
        }
    }
    Ok(())
}

async fn run_serve(args: &[String]) -> Result<(), String> {
    let mut cfg = if let Some(cfg_path) = flag_value(args, "--config")? {
        let raw = fs::read_to_string(&cfg_path)
            .map_err(|e| format!("failed to read config {cfg_path}: {e}"))?;
        serde_json::from_str::<HubFileConfig>(&raw)
            .map_err(|e| format!("invalid hub config JSON: {e}"))?
    } else {
        HubFileConfig {
            bind: default_bind(),
            data_dir: resolve_store_config(args)?.0,
            bounds: HubPolicyBounds::default(),
            webhook: None,
        }
    };

    if let Some(bind_override) = flag_value(args, "--bind")? {
        cfg.bind = bind_override;
    }
    if let Some(dir_override) = flag_value(args, "--data-dir")? {
        cfg.data_dir = PathBuf::from(dir_override);
    }
    if !cfg.data_dir.is_absolute() {
        return Err("data_dir must be an absolute path".to_owned());
    }
    cfg.bounds.validate()?;

    let addr: SocketAddr = cfg
        .bind
        .parse()
        .map_err(|_| format!("invalid bind socket address: {}", cfg.bind))?;
    let store = Arc::new(HubStore::open(&cfg.data_dir, cfg.bounds).map_err(|e| e.to_string())?);
    // Initial bounded retention sweep so offline/idle nodes expire stale history on startup.
    let _ = store.prune_expired_history(now_unix_ms(), 5_000);

    let sweep_store = Arc::clone(&store);
    let sweep_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(600));
        interval.tick().await;
        loop {
            interval.tick().await;
            let _ = sweep_store.prune_expired_history(now_unix_ms(), 5_000);
        }
    });

    let webhook = match cfg.webhook.clone() {
        Some(wh_cfg) => Arc::new(WebhookDispatcher::from_config(wh_cfg)?),
        None => Arc::new(WebhookDispatcher::disabled()),
    };

    let coord_store = Arc::clone(&store);
    let coord_webhook = Arc::clone(&webhook);
    let coord_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(15));
        interval.tick().await;
        loop {
            interval.tick().await;
            let now = now_unix_ms();
            let _ = coord_store.reconcile_coordination_tick(now);
            if coord_webhook.is_enabled() {
                if let Ok((online, stale, offline, warm_gap)) =
                    coord_store.collect_alert_counters(now)
                {
                    coord_webhook.evaluate_periodic_counters(online, stale, offline, warm_gap, now);
                }
            }
        }
    });

    let state = HubAppState::with_webhook(Arc::clone(&store), webhook);
    let router = build_router(state);

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("bind {addr} failed: {e}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("local_addr failed: {e}"))?;
    eprintln!(
        "runnermesh-hub {HUB_VERSION} listening on http://{local_addr} (headless observation API v{MESH_PROTOCOL_SCHEMA_VERSION})"
    );

    let serve_res = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| format!("hub server error: {e}"));

    coord_task.abort();
    let _ = coord_task.await;
    sweep_task.abort();
    let _ = sweep_task.await;
    let _ = store.checkpoint_wal();
    serve_res
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
