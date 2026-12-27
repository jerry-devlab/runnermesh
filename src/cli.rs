use std::{fmt, time::Duration};

use crate::{
    AgentCommand, AgentResponse, AgentSnapshot, DoctorReport, IpcClient, IpcEndpoint, IpcRequest,
    IpcResponse, IpcResponseBody, IpcTransportError, LinkKind, LinkState, ProbeId, UserMode,
    ZenOverride, IPC_PROTOCOL_VERSION,
};

/// Parsed first-release command surface. It intentionally mirrors
/// [`AgentCommand`] instead of owning operational state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CliCommand {
    Status {
        json: bool,
        diagnostic: bool,
    },
    Doctor {
        json: bool,
        diagnostic: bool,
    },
    Mode {
        mode: UserMode,
    },
    Zen {
        zen: ZenOverride,
    },
    ProbeList,
    ProbeEnabled {
        probe_id: ProbeId,
        enabled: bool,
    },
    RunnerStatus,
    Version,
    Runners {
        command: AgentCommand,
        json: bool,
    },
    RunnersOnboarding {
        json: bool,
    },
    RunnersSetup {
        dir: std::path::PathBuf,
        runner_archive: Option<std::path::PathBuf>,
        expected_sha256: Option<String>,
        apply: bool,
        json: bool,
    },
    Insights {
        json: bool,
    },
    Mesh {
        subcommand: MeshCliSubcommand,
        hub_url: Option<String>,
        credential_key: Option<String>,
        allow_insecure_loopback: bool,
        json: bool,
    },
    UpdateCheck {
        channel_url: Option<String>,
        allow_insecure_loopback: bool,
        json: bool,
    },
    BudgetStatus {
        json: bool,
    },
    BudgetSet {
        enabled: Option<bool>,
        daily_minutes: Option<u32>,
        max_continuous_minutes: Option<u32>,
        cooldown_minutes: Option<u32>,
        utc_offset_minutes: Option<i16>,
        json: bool,
    },
    BudgetReset {
        json: bool,
    },
    WorkflowAudit {
        path: Option<std::path::PathBuf>,
        fix_hint: bool,
        json: bool,
    },
    WorkflowInit {
        preset: crate::WorkflowInitPreset,
        output_dir: Option<std::path::PathBuf>,
        force: bool,
        json: bool,
    },
}

/// Explicit Mesh Hub observation & first-use onboarding subcommands (v0.4-A).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MeshCliSubcommand {
    Health,
    Version,
    Nodes {
        limit: usize,
        offset: usize,
    },
    NodeDetail {
        node_id: String,
    },
    NodeHistory {
        node_id: String,
        limit: usize,
    },
    InitIdentity {
        alias: Option<String>,
    },
    Register {
        node_id: Option<String>,
        alias: Option<String>,
        bootstrap_stdin: bool,
    },
    ViewerSetup {
        token_stdin: bool,
    },
    ManagerSetup {
        token_stdin: bool,
    },
    Enable,
    Disable,
    RemoteControl {
        enabled: bool,
    },
    CoordinationToggle {
        enabled: bool,
    },
    CoordinationStatus {
        limit: usize,
    },
    CoordinationEvaluate {
        dry_run: bool,
    },
    CoordinationSetPolicy {
        policy: runnermesh_protocol::CoordinationPolicy,
    },
    SendCommand {
        node_id: String,
        kind: runnermesh_protocol::MeshRemoteCommandKind,
        ttl_secs: u64,
        expected_policy_revision: Option<u64>,
        idempotency_key: Option<String>,
    },
    ListCommands {
        node_id: String,
        limit: usize,
    },
    DemandSignal {
        queued_jobs: u32,
        source_id: String,
        ttl_secs: u64,
        capability_tags: Vec<String>,
    },
    Metrics,
    Insights,
    AlertsStatus,
    AlertsTest,
    DeleteCredential,
}

/// Parses arguments after the executable name into the stable G05 command set.
pub fn parse_cli(arguments: &[String]) -> Result<CliCommand, CliError> {
    match arguments {
        [command] if command == "status" => Ok(CliCommand::Status {
            json: false,
            diagnostic: false,
        }),
        [command, format] if command == "status" && format == "--json" => Ok(CliCommand::Status {
            json: true,
            diagnostic: false,
        }),
        [command, format] if command == "status" && format == "--diagnostic" => {
            Ok(CliCommand::Status {
                json: false,
                diagnostic: true,
            })
        }
        [command, f1, f2]
            if command == "status"
                && ((f1 == "--json" && f2 == "--diagnostic")
                    || (f1 == "--diagnostic" && f2 == "--json")) =>
        {
            Ok(CliCommand::Status {
                json: true,
                diagnostic: true,
            })
        }
        [command] if command == "doctor" => Ok(CliCommand::Doctor {
            json: false,
            diagnostic: false,
        }),
        [command, format] if command == "doctor" && format == "--json" => Ok(CliCommand::Doctor {
            json: true,
            diagnostic: false,
        }),
        [command, format] if command == "doctor" && format == "--diagnostic" => {
            Ok(CliCommand::Doctor {
                json: false,
                diagnostic: true,
            })
        }
        [command, f1, f2]
            if command == "doctor"
                && ((f1 == "--json" && f2 == "--diagnostic")
                    || (f1 == "--diagnostic" && f2 == "--json")) =>
        {
            Ok(CliCommand::Doctor {
                json: true,
                diagnostic: true,
            })
        }
        [command, mode] if command == "mode" => Ok(CliCommand::Mode {
            mode: mode.parse().map_err(CliError::InvalidMode)?,
        }),
        [command, state] if command == "zen" && state == "on" => Ok(CliCommand::Zen {
            zen: ZenOverride::Enabled,
        }),
        [command, state] if command == "zen" && state == "off" => Ok(CliCommand::Zen {
            zen: ZenOverride::Disabled,
        }),
        [command, action, probe_id] if command == "probe" && action == "enable" => {
            Ok(CliCommand::ProbeEnabled {
                probe_id: ProbeId::new(probe_id.clone()).map_err(CliError::InvalidProbeId)?,
                enabled: true,
            })
        }
        [command, action, probe_id] if command == "probe" && action == "disable" => {
            Ok(CliCommand::ProbeEnabled {
                probe_id: ProbeId::new(probe_id.clone()).map_err(CliError::InvalidProbeId)?,
                enabled: false,
            })
        }
        [command, action] if command == "probe" && action == "list" => Ok(CliCommand::ProbeList),
        [command, action] if command == "runner" && action == "status" => {
            Ok(CliCommand::RunnerStatus)
        }
        [command] if command == "version" || command == "--version" => Ok(CliCommand::Version),
        args if args.first().map(String::as_str) == Some("runners") => parse_runners_cli(args),
        args if args.first().map(String::as_str) == Some("mesh") => parse_mesh_cli(args),
        args if args.first().map(String::as_str) == Some("update") => parse_update_cli(args),
        args if args.first().map(String::as_str) == Some("budget") => parse_budget_cli(args),
        args if args.first().map(String::as_str) == Some("workflow") => parse_workflow_cli(args),
        args if args.first().map(String::as_str) == Some("insights") => parse_insights_cli(args),
        _ => Err(CliError::Usage),
    }
}

fn parse_budget_cli(arguments: &[String]) -> Result<CliCommand, CliError> {
    let sub = arguments
        .get(1)
        .map(String::as_str)
        .ok_or(CliError::Usage)?;
    let mut json = false;
    match sub {
        "status" => {
            for arg in &arguments[2..] {
                if arg == "--json" {
                    json = true;
                } else {
                    return Err(CliError::Usage);
                }
            }
            Ok(CliCommand::BudgetStatus { json })
        }
        "reset" => {
            for arg in &arguments[2..] {
                if arg == "--json" {
                    json = true;
                } else {
                    return Err(CliError::Usage);
                }
            }
            Ok(CliCommand::BudgetReset { json })
        }
        "set" => {
            let mut enabled = None;
            let mut daily_minutes = None;
            let mut max_continuous_minutes = None;
            let mut cooldown_minutes = None;
            let mut utc_offset_minutes = None;
            let mut i = 2;
            while i < arguments.len() {
                match arguments[i].as_str() {
                    "--json" => {
                        json = true;
                        i += 1;
                    }
                    "--enabled" => {
                        let raw = arguments.get(i + 1).ok_or(CliError::Usage)?;
                        enabled = Some(match raw.as_str() {
                            "true" | "on" => true,
                            "false" | "off" => false,
                            _ => return Err(CliError::Usage),
                        });
                        i += 2;
                    }
                    "--daily-minutes" => {
                        let raw = arguments.get(i + 1).ok_or(CliError::Usage)?;
                        daily_minutes = Some(raw.parse::<u32>().map_err(|_| CliError::Usage)?);
                        i += 2;
                    }
                    "--max-continuous-minutes" => {
                        let raw = arguments.get(i + 1).ok_or(CliError::Usage)?;
                        max_continuous_minutes =
                            Some(raw.parse::<u32>().map_err(|_| CliError::Usage)?);
                        i += 2;
                    }
                    "--cooldown-minutes" => {
                        let raw = arguments.get(i + 1).ok_or(CliError::Usage)?;
                        cooldown_minutes = Some(raw.parse::<u32>().map_err(|_| CliError::Usage)?);
                        i += 2;
                    }
                    "--utc-offset-minutes" => {
                        let raw = arguments.get(i + 1).ok_or(CliError::Usage)?;
                        utc_offset_minutes = Some(raw.parse::<i16>().map_err(|_| CliError::Usage)?);
                        i += 2;
                    }
                    _ => return Err(CliError::Usage),
                }
            }
            Ok(CliCommand::BudgetSet {
                enabled,
                daily_minutes,
                max_continuous_minutes,
                cooldown_minutes,
                utc_offset_minutes,
                json,
            })
        }
        _ => Err(CliError::Usage),
    }
}

fn parse_insights_cli(arguments: &[String]) -> Result<CliCommand, CliError> {
    let mut json = false;
    for arg in &arguments[1..] {
        if arg == "--json" {
            json = true;
        } else {
            return Err(CliError::Usage);
        }
    }
    Ok(CliCommand::Insights { json })
}

fn parse_workflow_cli(arguments: &[String]) -> Result<CliCommand, CliError> {
    let sub = arguments
        .get(1)
        .map(String::as_str)
        .ok_or(CliError::Usage)?;
    match sub {
        "audit" => {
            let mut path: Option<std::path::PathBuf> = None;
            let mut fix_hint = false;
            let mut json = false;
            for arg in &arguments[2..] {
                if arg == "--json" {
                    json = true;
                } else if arg == "--fix-hint" {
                    fix_hint = true;
                } else if arg.starts_with('-') || path.is_some() {
                    return Err(CliError::Usage);
                } else {
                    path = Some(std::path::PathBuf::from(arg));
                }
            }
            Ok(CliCommand::WorkflowAudit {
                path,
                fix_hint,
                json,
            })
        }
        "init" => {
            let mut preset = crate::WorkflowInitPreset::OssDualTrack;
            let mut output_dir: Option<std::path::PathBuf> = None;
            let mut force = false;
            let mut json = false;
            let mut i = 2;
            while i < arguments.len() {
                match arguments[i].as_str() {
                    "--json" => {
                        json = true;
                        i += 1;
                    }
                    "--force" => {
                        force = true;
                        i += 1;
                    }
                    "--preset" => {
                        let raw = arguments.get(i + 1).ok_or(CliError::Usage)?;
                        preset = crate::WorkflowInitPreset::parse(raw).ok_or(CliError::Usage)?;
                        i += 2;
                    }
                    "--output-dir" => {
                        let raw = arguments.get(i + 1).ok_or(CliError::Usage)?;
                        output_dir = Some(std::path::PathBuf::from(raw));
                        i += 2;
                    }
                    _ => return Err(CliError::Usage),
                }
            }
            Ok(CliCommand::WorkflowInit {
                preset,
                output_dir,
                force,
                json,
            })
        }
        _ => Err(CliError::Usage),
    }
}

fn parse_update_cli(arguments: &[String]) -> Result<CliCommand, CliError> {
    if arguments.get(1).map(String::as_str) != Some("check") {
        return Err(CliError::Usage);
    }
    let mut channel_url: Option<String> = None;
    let mut allow_insecure_loopback = false;
    let mut json = false;
    let mut i = 2;
    while i < arguments.len() {
        match arguments[i].as_str() {
            "--json" => {
                json = true;
                i += 1;
            }
            "--allow-insecure-loopback" => {
                allow_insecure_loopback = true;
                i += 1;
            }
            "--channel-url" => {
                let url = arguments.get(i + 1).ok_or(CliError::Usage)?.clone();
                if crate::looks_like_secret_token(&url)
                    || runnermesh_protocol::looks_like_secret(&url)
                {
                    return Err(CliError::Usage);
                }
                channel_url = Some(url);
                i += 2;
            }
            _ => return Err(CliError::Usage),
        }
    }
    Ok(CliCommand::UpdateCheck {
        channel_url,
        allow_insecure_loopback,
        json,
    })
}

fn parse_mesh_cli(arguments: &[String]) -> Result<CliCommand, CliError> {
    let mut json = false;
    let mut allow_insecure_loopback = false;
    let mut hub_url: Option<String> = None;
    let mut credential_key: Option<String> = None;
    let mut node_id: Option<String> = None;
    let mut alias: Option<String> = None;
    let mut bootstrap_stdin = false;
    let mut token_stdin = false;
    let mut limit: usize = 100;
    let mut offset: usize = 0;
    let mut ttl_secs: u64 = runnermesh_protocol::DEFAULT_COMMAND_TTL_SECS;
    let mut expected_policy_revision: Option<u64> = None;
    let mut idempotency_key: Option<String> = None;
    let mut coord_enabled: Option<bool> = None;
    let mut coord_target_warm: Option<u32> = None;
    let mut coord_cooldown: Option<u64> = None;
    let mut coord_lease_ttl: Option<u64> = None;
    let mut coord_max_per_hour: Option<u32> = None;
    let mut coord_max_cpu: Option<u8> = None;
    let mut demand_queued_jobs: Option<u32> = None;
    let mut demand_source_id: Option<String> = None;
    let mut demand_tags: Vec<String> = Vec::new();
    let mut positional: Vec<&str> = Vec::new();

    let mut i = 1;
    while i < arguments.len() {
        match arguments[i].as_str() {
            "--json" => {
                json = true;
                i += 1;
            }
            "--allow-insecure-loopback" => {
                allow_insecure_loopback = true;
                i += 1;
            }
            "--bootstrap-stdin" => {
                bootstrap_stdin = true;
                i += 1;
            }
            "--token-stdin" => {
                token_stdin = true;
                i += 1;
            }
            "--hub-url" => {
                hub_url = Some(arguments.get(i + 1).ok_or(CliError::Usage)?.clone());
                i += 2;
            }
            "--node-id" => {
                node_id = Some(arguments.get(i + 1).ok_or(CliError::Usage)?.clone());
                i += 2;
            }
            "--alias" => {
                alias = Some(arguments.get(i + 1).ok_or(CliError::Usage)?.clone());
                i += 2;
            }
            "--credential-key" => {
                let key = arguments.get(i + 1).ok_or(CliError::Usage)?.clone();
                if crate::looks_like_secret_token(&key)
                    || runnermesh_protocol::looks_like_secret(&key)
                {
                    return Err(CliError::Usage);
                }
                credential_key = Some(key);
                i += 2;
            }
            "--limit" => {
                limit = arguments
                    .get(i + 1)
                    .ok_or(CliError::Usage)?
                    .parse::<usize>()
                    .map_err(|_| CliError::Usage)?;
                i += 2;
            }
            "--offset" => {
                offset = arguments
                    .get(i + 1)
                    .ok_or(CliError::Usage)?
                    .parse::<usize>()
                    .map_err(|_| CliError::Usage)?;
                i += 2;
            }
            "--ttl" => {
                ttl_secs = arguments
                    .get(i + 1)
                    .ok_or(CliError::Usage)?
                    .parse::<u64>()
                    .map_err(|_| CliError::Usage)?;
                i += 2;
            }
            "--expected-revision" => {
                expected_policy_revision = Some(
                    arguments
                        .get(i + 1)
                        .ok_or(CliError::Usage)?
                        .parse::<u64>()
                        .map_err(|_| CliError::Usage)?,
                );
                i += 2;
            }
            "--idempotency-key" => {
                idempotency_key = Some(arguments.get(i + 1).ok_or(CliError::Usage)?.clone());
                i += 2;
            }
            "--enabled" => {
                let raw = arguments.get(i + 1).ok_or(CliError::Usage)?;
                coord_enabled = Some(match raw.as_str() {
                    "true" | "on" => true,
                    "false" | "off" => false,
                    _ => return Err(CliError::Usage),
                });
                i += 2;
            }
            "--target" => {
                coord_target_warm = Some(
                    arguments
                        .get(i + 1)
                        .ok_or(CliError::Usage)?
                        .parse::<u32>()
                        .map_err(|_| CliError::Usage)?,
                );
                i += 2;
            }
            "--cooldown" => {
                coord_cooldown = Some(
                    arguments
                        .get(i + 1)
                        .ok_or(CliError::Usage)?
                        .parse::<u64>()
                        .map_err(|_| CliError::Usage)?,
                );
                i += 2;
            }
            "--queued-jobs" => {
                demand_queued_jobs = Some(
                    arguments
                        .get(i + 1)
                        .ok_or(CliError::Usage)?
                        .parse::<u32>()
                        .map_err(|_| CliError::Usage)?,
                );
                i += 2;
            }
            "--source-id" => {
                let sid = arguments.get(i + 1).ok_or(CliError::Usage)?.clone();
                if crate::looks_like_secret_token(&sid)
                    || runnermesh_protocol::looks_like_secret(&sid)
                {
                    return Err(CliError::Usage);
                }
                demand_source_id = Some(sid);
                i += 2;
            }
            "--tag" => {
                let tag = arguments.get(i + 1).ok_or(CliError::Usage)?.clone();
                if crate::looks_like_secret_token(&tag)
                    || runnermesh_protocol::looks_like_secret(&tag)
                {
                    return Err(CliError::Usage);
                }
                demand_tags.push(tag);
                i += 2;
            }
            "--lease-ttl" => {
                coord_lease_ttl = Some(
                    arguments
                        .get(i + 1)
                        .ok_or(CliError::Usage)?
                        .parse::<u64>()
                        .map_err(|_| CliError::Usage)?,
                );
                i += 2;
            }
            "--max-per-hour" => {
                coord_max_per_hour = Some(
                    arguments
                        .get(i + 1)
                        .ok_or(CliError::Usage)?
                        .parse::<u32>()
                        .map_err(|_| CliError::Usage)?,
                );
                i += 2;
            }
            "--max-cpu" => {
                coord_max_cpu = Some(
                    arguments
                        .get(i + 1)
                        .ok_or(CliError::Usage)?
                        .parse::<u8>()
                        .map_err(|_| CliError::Usage)?,
                );
                i += 2;
            }
            // Reject any plaintext secret flags so raw tokens never appear in process argv or shell history.
            "--token" | "--bootstrap-token" | "--viewer-token" | "--manager-token" | "--secret" => {
                return Err(CliError::Usage);
            }
            val if !val.starts_with("--") => {
                positional.push(val);
                i += 1;
            }
            _ => return Err(CliError::Usage),
        }
    }

    let subcommand = match positional.as_slice() {
        ["health"] => MeshCliSubcommand::Health,
        ["version"] => MeshCliSubcommand::Version,
        ["nodes"] => MeshCliSubcommand::Nodes { limit, offset },
        ["node", id] | ["nodes", "detail", id] => MeshCliSubcommand::NodeDetail {
            node_id: (*id).to_owned(),
        },
        ["history", id] | ["nodes", "history", id] => MeshCliSubcommand::NodeHistory {
            node_id: (*id).to_owned(),
            limit,
        },
        ["init-identity"] => MeshCliSubcommand::InitIdentity { alias },
        ["register"] => {
            if hub_url.is_none() {
                return Err(CliError::Usage);
            }
            MeshCliSubcommand::Register {
                node_id,
                alias,
                bootstrap_stdin,
            }
        }
        ["viewer-setup"] => {
            if hub_url.is_none() {
                return Err(CliError::Usage);
            }
            MeshCliSubcommand::ViewerSetup { token_stdin }
        }
        ["manager-setup"] => {
            if hub_url.is_none() {
                return Err(CliError::Usage);
            }
            MeshCliSubcommand::ManagerSetup { token_stdin }
        }
        ["enable"] => MeshCliSubcommand::Enable,
        ["disable"] => MeshCliSubcommand::Disable,
        ["remote-control", "enable"] => MeshCliSubcommand::RemoteControl { enabled: true },
        ["remote-control", "disable"] => MeshCliSubcommand::RemoteControl { enabled: false },
        ["coordination", "enable"] => MeshCliSubcommand::CoordinationToggle { enabled: true },
        ["coordination", "disable"] => MeshCliSubcommand::CoordinationToggle { enabled: false },
        ["coordination", "status"] => MeshCliSubcommand::CoordinationStatus { limit },
        ["coordination", "dry-run"] => MeshCliSubcommand::CoordinationEvaluate { dry_run: true },
        ["coordination", "evaluate"] => MeshCliSubcommand::CoordinationEvaluate { dry_run: false },
        ["coordination", "set-policy"] => {
            let mut policy = runnermesh_protocol::CoordinationPolicy::default();
            if let Some(v) = coord_enabled {
                policy.enabled = v;
            }
            if let Some(v) = coord_target_warm {
                policy.target_warm_admitted_runners = v;
            }
            if let Some(v) = coord_cooldown {
                policy.min_switch_cooldown_secs = v;
            }
            if let Some(v) = coord_lease_ttl {
                policy.lease_ttl_secs = v;
            }
            if let Some(v) = coord_max_per_hour {
                policy.max_commands_per_hour = v;
            }
            if let Some(v) = coord_max_cpu {
                policy.max_host_cpu_percent = v;
            }
            MeshCliSubcommand::CoordinationSetPolicy { policy }
        }
        ["commands", id] => MeshCliSubcommand::ListCommands {
            node_id: (*id).to_owned(),
            limit,
        },
        ["command", id, "set-mode", mode] => {
            let parsed = mode.parse::<UserMode>().map_err(CliError::InvalidMode)?;
            MeshCliSubcommand::SendCommand {
                node_id: (*id).to_owned(),
                kind: runnermesh_protocol::MeshRemoteCommandKind::SetMode {
                    mode: parsed.to_string(),
                },
                ttl_secs,
                expected_policy_revision,
                idempotency_key,
            }
        }
        ["command", id, "set-zen", state] if *state == "on" || *state == "off" => {
            MeshCliSubcommand::SendCommand {
                node_id: (*id).to_owned(),
                kind: runnermesh_protocol::MeshRemoteCommandKind::SetZen {
                    enabled: *state == "on",
                },
                ttl_secs,
                expected_policy_revision,
                idempotency_key,
            }
        }
        ["command", id, "set-resource-control", state] if *state == "on" || *state == "off" => {
            MeshCliSubcommand::SendCommand {
                node_id: (*id).to_owned(),
                kind: runnermesh_protocol::MeshRemoteCommandKind::SetResourceControl {
                    enabled: *state == "on",
                },
                ttl_secs,
                expected_policy_revision,
                idempotency_key,
            }
        }
        ["command", id, "suspend-admission"] => MeshCliSubcommand::SendCommand {
            node_id: (*id).to_owned(),
            kind: runnermesh_protocol::MeshRemoteCommandKind::SuspendAdmission {
                reason_code: "remote-operator-suspend".to_owned(),
            },
            ttl_secs,
            expected_policy_revision,
            idempotency_key,
        },
        ["command", id, "drain"] => MeshCliSubcommand::SendCommand {
            node_id: (*id).to_owned(),
            kind: runnermesh_protocol::MeshRemoteCommandKind::RequestNaturalDrain,
            ttl_secs,
            expected_policy_revision,
            idempotency_key,
        },
        ["demand-signal"] => {
            let queued_jobs = demand_queued_jobs.ok_or(CliError::Usage)?;
            let source_id = demand_source_id.ok_or(CliError::Usage)?;
            MeshCliSubcommand::DemandSignal {
                queued_jobs,
                source_id,
                ttl_secs,
                capability_tags: demand_tags,
            }
        }
        ["metrics"] => MeshCliSubcommand::Metrics,
        ["insights"] => MeshCliSubcommand::Insights,
        ["alerts", "status"] => MeshCliSubcommand::AlertsStatus,
        ["alerts", "test"] => MeshCliSubcommand::AlertsTest,
        ["delete-credential"] => {
            if credential_key.is_none() {
                return Err(CliError::Usage);
            }
            MeshCliSubcommand::DeleteCredential
        }
        _ => return Err(CliError::Usage),
    };
    Ok(CliCommand::Mesh {
        subcommand,
        hub_url,
        credential_key,
        allow_insecure_loopback,
        json,
    })
}

fn parse_runners_cli(arguments: &[String]) -> Result<CliCommand, CliError> {
    let json = arguments.iter().any(|argument| argument == "--json");
    let prepare_only = arguments.iter().any(|argument| argument == "--prepare");
    let when_idle = arguments.iter().any(|argument| argument == "--when-idle");
    let all = arguments.iter().any(|argument| argument == "--all");
    if arguments.get(1).map(String::as_str) == Some("configure-admission") {
        return parse_configure_admission_cli(arguments, json, prepare_only);
    }
    if arguments.get(1).map(String::as_str) == Some("setup") {
        return parse_runners_setup_cli(arguments);
    }
    let positional: Vec<&str> = arguments
        .iter()
        .map(String::as_str)
        .filter(|argument| !matches!(*argument, "--json" | "--prepare" | "--when-idle" | "--all"))
        .collect();
    if positional.as_slice() == ["runners", "onboarding"] {
        if prepare_only || when_idle || all {
            return Err(CliError::Usage);
        }
        return Ok(CliCommand::RunnersOnboarding { json });
    }
    let command = match positional.as_slice() {
        ["runners", "list"] => AgentCommand::RunnersList,
        ["runners", "discover"] => AgentCommand::RunnersDiscover,
        ["runners", "inspect", key] => AgentCommand::RunnersInspect {
            local_runner_key: (*key).to_owned(),
        },
        ["runners", "enroll", key] => AgentCommand::RunnersEnroll {
            local_runner_key: (*key).to_owned(),
            prepare_only,
        },
        ["runners", "enable-all"] => AgentCommand::RunnersEnableAll { prepare_only },
        ["runners", "enable"] if all => AgentCommand::RunnersEnableAll { prepare_only },
        ["runners", "enable", key] => AgentCommand::RunnersEnable {
            local_runner_key: (*key).to_owned(),
            prepare_only,
        },
        ["runners", "disable-all"] => AgentCommand::RunnersDisableAll {
            when_idle,
            prepare_only,
        },
        ["runners", "disable"] if all => AgentCommand::RunnersDisableAll {
            when_idle,
            prepare_only,
        },
        ["runners", "disable", key] => AgentCommand::RunnersDisable {
            local_runner_key: (*key).to_owned(),
            when_idle,
            prepare_only,
        },
        ["runners", "reconcile", key] => AgentCommand::RunnersReconcile {
            local_runner_key: (*key).to_owned(),
            prepare_only,
        },
        ["runners", "forget", key] => AgentCommand::RunnersForget {
            local_runner_key: (*key).to_owned(),
            prepare_only,
        },
        ["runners", "status"] => AgentCommand::RunnersStatus {
            local_runner_key: None,
        },
        ["runners", "status", key] => AgentCommand::RunnersStatus {
            local_runner_key: Some((*key).to_owned()),
        },
        _ => return Err(CliError::Usage),
    };
    Ok(CliCommand::Runners { command, json })
}

fn parse_runners_setup_cli(arguments: &[String]) -> Result<CliCommand, CliError> {
    let mut dir: Option<std::path::PathBuf> = None;
    let mut runner_archive: Option<std::path::PathBuf> = None;
    let mut expected_sha256: Option<String> = None;
    let mut apply = false;
    let mut json = false;
    let mut i = 2;
    while i < arguments.len() {
        match arguments[i].as_str() {
            "--dir" => {
                let raw = arguments.get(i + 1).ok_or(CliError::Usage)?;
                dir = Some(std::path::PathBuf::from(raw));
                i += 2;
            }
            "--runner-archive" => {
                let raw = arguments.get(i + 1).ok_or(CliError::Usage)?;
                runner_archive = Some(std::path::PathBuf::from(raw));
                i += 2;
            }
            "--expected-sha256" => {
                let raw = arguments.get(i + 1).ok_or(CliError::Usage)?;
                expected_sha256 = Some(raw.clone());
                i += 2;
            }
            "--apply" => {
                apply = true;
                i += 1;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            _ => return Err(CliError::Usage),
        }
    }
    let dir = dir.ok_or(CliError::Usage)?;
    Ok(CliCommand::RunnersSetup {
        dir,
        runner_archive,
        expected_sha256,
        apply,
        json,
    })
}

fn parse_configure_admission_cli(
    arguments: &[String],
    json: bool,
    prepare_only: bool,
) -> Result<CliCommand, CliError> {
    let mut local_runner_key = None;
    let mut managed_admission = None;
    let mut credential_key = None;
    let mut credential_provider = None;
    let mut index = 2usize;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--json" | "--prepare" => index += 1,
            "--managed-admission" => {
                let value = arguments.get(index + 1).ok_or(CliError::Usage)?;
                managed_admission = Some(match value.to_ascii_lowercase().as_str() {
                    "on" | "true" | "1" => true,
                    "off" | "false" | "0" => false,
                    _ => return Err(CliError::Usage),
                });
                index += 2;
            }
            "--credential-key" => {
                credential_key = Some(arguments.get(index + 1).ok_or(CliError::Usage)?.clone());
                index += 2;
            }
            "--credential-provider" => {
                credential_provider =
                    Some(arguments.get(index + 1).ok_or(CliError::Usage)?.clone());
                index += 2;
            }
            value if !value.starts_with("--") && local_runner_key.is_none() => {
                local_runner_key = Some(value.to_owned());
                index += 1;
            }
            _ => return Err(CliError::Usage),
        }
    }
    let local_runner_key = local_runner_key.ok_or(CliError::Usage)?;
    let managed_admission = managed_admission.ok_or(CliError::Usage)?;
    if credential_provider.is_some() && credential_key.is_none() {
        return Err(CliError::Usage);
    }
    if managed_admission && credential_key.is_none() {
        return Err(CliError::Usage);
    }
    if !managed_admission && credential_key.is_some() {
        return Err(CliError::Usage);
    }
    let credential_ref = match credential_key {
        Some(key) => {
            let provider = credential_provider
                .unwrap_or_else(|| crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER.to_owned());
            Some(crate::CredentialReference::new(provider, key).map_err(|_| CliError::Usage)?)
        }
        None => None,
    };
    Ok(CliCommand::Runners {
        command: AgentCommand::RunnersConfigureAdmission {
            local_runner_key,
            managed_admission,
            credential_ref,
            prepare_only,
        },
        json,
    })
}

/// The transport boundary used by CLI tests and the real local IPC client.
pub trait AgentTransport {
    fn call(&self, request: IpcRequest) -> Result<IpcResponse, IpcTransportError>;
}

/// The normal local CLI transport. Resolving the endpoint lazily ensures that
/// `runnermesh version` works without requiring an Agent or Windows IPC.
#[derive(Clone, Debug)]
pub struct LocalAgentTransport {
    timeout: Duration,
    endpoint_override: Option<IpcEndpoint>,
}

impl LocalAgentTransport {
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            endpoint_override: None,
        }
    }

    pub fn with_endpoint(timeout: Duration, endpoint: IpcEndpoint) -> Self {
        Self {
            timeout,
            endpoint_override: Some(endpoint),
        }
    }
}

impl AgentTransport for LocalAgentTransport {
    fn call(&self, request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
        let endpoint = match &self.endpoint_override {
            Some(ep) => ep.clone(),
            None => IpcEndpoint::for_current_user()?,
        };
        IpcClient::new(endpoint, self.timeout).call(request)
    }
}

/// Executes a parsed command by rendering authoritative Agent responses. The
/// CLI never derives policy, runner, or probe state itself.
pub fn execute_cli(
    arguments: &[String],
    transport: &impl AgentTransport,
    version: &str,
) -> Result<String, CliError> {
    match parse_cli(arguments)? {
        CliCommand::Status { json, diagnostic } => {
            let snapshot = request_snapshot(transport, AgentCommand::GetSnapshot)?;
            if json {
                render_json(&snapshot)
            } else if diagnostic {
                Ok(render_snapshot_diagnostic_text(&snapshot))
            } else {
                Ok(render_snapshot_text(&snapshot))
            }
        }
        CliCommand::Doctor { json, diagnostic } => {
            let report = request_doctor(transport)?;
            if json {
                render_json(&report)
            } else if diagnostic {
                Ok(render_doctor_diagnostic_text(&report))
            } else {
                Ok(render_doctor_text(&report))
            }
        }
        CliCommand::Mode { mode } => {
            let snapshot = request_snapshot(transport, AgentCommand::SetMode { mode })?;
            Ok(render_snapshot_text(&snapshot))
        }
        CliCommand::Zen { zen } => {
            let snapshot = request_snapshot(transport, AgentCommand::SetZen { zen })?;
            Ok(render_snapshot_text(&snapshot))
        }
        CliCommand::ProbeList => {
            let snapshot = request_snapshot(transport, AgentCommand::GetSnapshot)?;
            Ok(render_probe_list(&snapshot))
        }
        CliCommand::ProbeEnabled { probe_id, enabled } => {
            let snapshot = request_snapshot(
                transport,
                AgentCommand::SetProbeEnabled { probe_id, enabled },
            )?;
            Ok(render_probe_list(&snapshot))
        }
        CliCommand::RunnerStatus => {
            let snapshot = request_snapshot(transport, AgentCommand::GetRunnerStatus)?;
            Ok(render_runner_status(&snapshot))
        }
        CliCommand::Version => Ok(format!("runnermesh {version}")),
        CliCommand::Runners { command, json } => {
            let report = request_runners(transport, command)?;
            if json {
                render_json(&report)
            } else {
                Ok(render_runners_text(&report))
            }
        }
        CliCommand::RunnersOnboarding { json } => {
            let report = request_runner_onboarding(transport)?;
            if json {
                render_json(&report)
            } else {
                Ok(crate::render_runner_onboarding_text(&report))
            }
        }
        CliCommand::RunnersSetup {
            dir,
            runner_archive,
            expected_sha256,
            apply,
            json,
        } => {
            let report = crate::prepare_or_apply_user_session_setup(&crate::RunnerSetupRequest {
                target_dir: dir,
                runner_archive,
                expected_sha256,
                apply,
            })
            .map_err(CliError::RunnerSetup)?;
            if json {
                render_json(&report)
            } else {
                Ok(crate::render_runner_setup_text(&report))
            }
        }
        CliCommand::Insights { json } => {
            let summary = request_local_insights(transport)?;
            if json {
                render_json(&summary)
            } else {
                Ok(crate::render_local_insights_text(&summary))
            }
        }
        CliCommand::Mesh {
            subcommand,
            hub_url,
            credential_key,
            allow_insecure_loopback,
            json,
        } => execute_mesh_cli(
            subcommand,
            hub_url.as_deref(),
            credential_key.as_deref(),
            allow_insecure_loopback,
            json,
            transport,
            version,
        ),
        CliCommand::UpdateCheck {
            channel_url,
            allow_insecure_loopback,
            json,
        } => {
            let res = crate::check_release_channel(channel_url.as_deref(), allow_insecure_loopback);
            if json {
                render_json(&res)
            } else {
                let mut lines = vec![
                    format!("status={:?}", res.status),
                    format!("current={} ({})", res.current_version, res.current_target),
                    format!("reason={}", res.reason_code),
                ];
                if let Some(latest) = &res.latest_version {
                    lines.push(format!("latest={latest}"));
                }
                if let Some(sha) = &res.artifact_sha256 {
                    lines.push(format!("sha256={sha}"));
                }
                if let Some(cmd) = &res.guided_upgrade_command {
                    lines.push(format!("guided_upgrade={cmd}"));
                }
                Ok(lines.join("\n"))
            }
        }
        CliCommand::BudgetStatus { json } => {
            let snapshot = request_snapshot(transport, AgentCommand::GetSnapshot)?;
            if json {
                render_json(&serde_json::json!({
                    "config": snapshot.supply_budget,
                    "status": snapshot.supply_budget_status,
                }))
            } else {
                let s = &snapshot.supply_budget_status;
                Ok(format!(
                    "Supply budget: {:?} (enabled={})\nDaily used: {}m / {}m\nContinuous busy: {}m / {}m (cooldown remaining: {}s)",
                    s.state,
                    s.enabled,
                    s.daily_used_secs / 60,
                    s.daily_budget_secs / 60,
                    s.continuous_busy_secs / 60,
                    s.max_continuous_busy_secs / 60,
                    s.cooldown_remaining_secs
                ))
            }
        }
        CliCommand::BudgetSet {
            enabled,
            daily_minutes,
            max_continuous_minutes,
            cooldown_minutes,
            utc_offset_minutes,
            json,
        } => {
            let snapshot = request_snapshot(transport, AgentCommand::GetSnapshot)?;
            let mut next = snapshot.supply_budget;
            if let Some(v) = enabled {
                next.enabled = v;
            }
            if let Some(v) = daily_minutes {
                next.daily_ci_minutes_budget = v;
            }
            if let Some(v) = max_continuous_minutes {
                next.max_continuous_busy_minutes = v;
            }
            if let Some(v) = cooldown_minutes {
                next.cooldown_minutes = v;
            }
            if let Some(v) = utc_offset_minutes {
                next.reset_utc_offset_minutes = v;
            }
            let updated =
                request_snapshot(transport, AgentCommand::SetSupplyBudget { budget: next })?;
            if json {
                render_json(&serde_json::json!({
                    "config": updated.supply_budget,
                    "status": updated.supply_budget_status,
                }))
            } else {
                Ok(format!(
                    "Updated supply budget: enabled={} daily={}m max_continuous={}m cooldown={}m",
                    updated.supply_budget.enabled,
                    updated.supply_budget.daily_ci_minutes_budget,
                    updated.supply_budget.max_continuous_busy_minutes,
                    updated.supply_budget.cooldown_minutes
                ))
            }
        }
        CliCommand::BudgetReset { json } => {
            let updated = request_snapshot(transport, AgentCommand::ResetSupplyBudgetCounters)?;
            if json {
                render_json(&updated.supply_budget_status)
            } else {
                Ok(format!(
                    "Reset supply budget counters: state={:?} daily_used={}s",
                    updated.supply_budget_status.state,
                    updated.supply_budget_status.daily_used_secs
                ))
            }
        }
        CliCommand::WorkflowAudit {
            path,
            fix_hint,
            json,
        } => {
            let target = path.unwrap_or_else(|| std::path::PathBuf::from(".github/workflows"));
            let report = crate::audit_workflow_path(&target).map_err(CliError::WorkflowAudit)?;
            let rendered = if json {
                render_json(&report)?
            } else {
                crate::render_workflow_audit_text_with_hints(&report, fix_hint)
            };
            if report.passed {
                Ok(rendered)
            } else {
                Err(CliError::WorkflowAuditFailed(rendered))
            }
        }
        CliCommand::WorkflowInit {
            preset,
            output_dir,
            force,
            json,
        } => {
            let target =
                output_dir.unwrap_or_else(|| std::path::PathBuf::from(".github/workflows"));
            let report = crate::init_workflow_templates(&target, preset, force)
                .map_err(CliError::WorkflowInit)?;
            if json {
                render_json(&report)
            } else {
                Ok(crate::render_workflow_init_text(&report))
            }
        }
    }
}

fn load_saved_viewer_defaults() -> crate::MeshViewerConfig {
    crate::default_viewer_config_path()
        .ok()
        .and_then(|p| crate::load_viewer_config_file(&p).ok())
        .unwrap_or_default()
}

fn resolve_mesh_cli_viewer_token(
    credential_key: Option<&str>,
) -> Result<crate::CredentialLease, CliError> {
    let saved = load_saved_viewer_defaults();
    let effective_key = credential_key
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .or_else(|| {
            let k = saved.credential_key.trim();
            if k.is_empty() {
                None
            } else {
                Some(k)
            }
        });
    let Some(key) = effective_key else {
        return Err(CliError::Mesh(
            crate::MeshClientError::CredentialUnavailable("mesh-viewer-credential-required"),
        ));
    };
    crate::validate_owned_mesh_credential_key(key)
        .map_err(|code| CliError::Mesh(crate::MeshClientError::CredentialUnavailable(code)))?;
    #[cfg(any(windows, unix))]
    {
        use crate::MeshTokenSource;
        #[cfg(windows)]
        let lease = crate::WindowsMeshTokenSource
            .resolve_token(key)
            .map_err(CliError::Mesh)?;
        #[cfg(unix)]
        let lease = crate::LinuxMeshCredentialStore
            .resolve_token(key)
            .map_err(CliError::Mesh)?;
        let raw = std::str::from_utf8(lease.expose_for_transport()).map_err(|_| {
            CliError::Mesh(crate::MeshClientError::CredentialUnavailable(
                "mesh-viewer-token-invalid",
            ))
        })?;
        if !raw.starts_with("rmv_") && !raw.starts_with("rmm_") {
            return Err(CliError::Onboarding(
                crate::MeshOnboardingError::WrongTokenScope("expected-viewer-read-token-rmv"),
            ));
        }
        Ok(lease)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = key;
        Err(CliError::Mesh(
            crate::MeshClientError::CredentialUnavailable("mesh-credential-store-unavailable"),
        ))
    }
}

fn resolve_mesh_cli_manager_token(
    credential_key: Option<&str>,
) -> Result<crate::CredentialLease, CliError> {
    let saved = load_saved_viewer_defaults();
    let effective_key = credential_key
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .or_else(|| {
            saved
                .manager_credential_key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
        });
    let Some(key) = effective_key else {
        return Err(CliError::Mesh(
            crate::MeshClientError::CredentialUnavailable("mesh-manager-credential-required"),
        ));
    };
    crate::validate_owned_mesh_credential_key(key)
        .map_err(|code| CliError::Mesh(crate::MeshClientError::CredentialUnavailable(code)))?;
    #[cfg(any(windows, unix))]
    {
        use crate::MeshTokenSource;
        #[cfg(windows)]
        let lease = crate::WindowsMeshTokenSource
            .resolve_token(key)
            .map_err(CliError::Mesh)?;
        #[cfg(unix)]
        let lease = crate::LinuxMeshCredentialStore
            .resolve_token(key)
            .map_err(CliError::Mesh)?;
        let raw = std::str::from_utf8(lease.expose_for_transport()).map_err(|_| {
            CliError::Mesh(crate::MeshClientError::CredentialUnavailable(
                "mesh-manager-token-invalid",
            ))
        })?;
        if !raw.starts_with("rmm_") {
            return Err(CliError::Onboarding(
                crate::MeshOnboardingError::WrongTokenScope("expected-manager-control-token-rmm"),
            ));
        }
        Ok(lease)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = key;
        Err(CliError::Mesh(
            crate::MeshClientError::CredentialUnavailable("mesh-credential-store-unavailable"),
        ))
    }
}

fn execute_mesh_cli(
    subcommand: MeshCliSubcommand,
    hub_url: Option<&str>,
    credential_key: Option<&str>,
    allow_insecure_loopback: bool,
    json: bool,
    transport: &impl AgentTransport,
    version: &str,
) -> Result<String, CliError> {
    match subcommand {
        MeshCliSubcommand::InitIdentity { alias } => {
            let existing = request_snapshot(transport, AgentCommand::GetSnapshot).ok();
            let existing_id = existing
                .as_ref()
                .and_then(|s| s.mesh_config.node_id.as_deref());
            let existing_salt = existing
                .as_ref()
                .and_then(|s| s.mesh_config.node_salt.as_deref());
            let prepared =
                crate::prepare_node_identity(existing_id, existing_salt, alias.as_deref())
                    .map_err(|code| {
                        CliError::Onboarding(crate::MeshOnboardingError::InvalidInput(code))
                    })?;
            if json {
                return render_json(&prepared);
            }
            return Ok(format!(
                "node_id={}\nreused_existing={}\ndefault_credential_key={}\nhub_admin_command={}",
                prepared.node_id,
                prepared.reused_existing,
                prepared.default_credential_key,
                prepared.admin_provision_hint
            ));
        }
        MeshCliSubcommand::Register {
            node_id,
            alias,
            bootstrap_stdin,
        } => {
            let url = hub_url.ok_or(CliError::Usage)?;
            let existing_snap = request_snapshot(transport, AgentCommand::GetSnapshot)?;
            let prepared = crate::prepare_node_identity(
                node_id
                    .as_deref()
                    .or(existing_snap.mesh_config.node_id.as_deref()),
                existing_snap.mesh_config.node_salt.as_deref(),
                alias.as_deref(),
            )
            .map_err(|code| CliError::Onboarding(crate::MeshOnboardingError::InvalidInput(code)))?;
            let effective_key = credential_key
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| prepared.default_credential_key.clone());

            #[cfg(any(windows, unix))]
            let bootstrap_lease = crate::read_secret_from_console_or_stdin(
                "Enter one-time Hub bootstrap token (rmb_..., input hidden): ",
                bootstrap_stdin,
            )
            .map_err(CliError::Onboarding)?;
            #[cfg(not(any(windows, unix)))]
            let bootstrap_lease = {
                let _ = bootstrap_stdin;
                let stdin = std::io::stdin();
                crate::read_secret_from_reader(stdin.lock()).map_err(CliError::Onboarding)?
            };

            let req = crate::NodeEnrollmentRequest {
                hub_url: url.to_owned(),
                node_id: prepared.node_id,
                node_salt: prepared.node_salt,
                display_alias: alias,
                credential_key: effective_key,
                agent_version: version.to_owned(),
                allow_insecure_loopback,
            };

            #[cfg(windows)]
            let store = crate::WindowsMeshCredentialStore;
            #[cfg(unix)]
            let store = crate::LinuxMeshCredentialStore;
            #[cfg(not(any(windows, unix)))]
            let store = crate::InMemoryMeshCredentialStore::with_write_failure();

            let receipt = crate::enroll_node(&req, &bootstrap_lease, &store, |mesh_cfg| {
                request_snapshot(transport, AgentCommand::SetMeshConfig { config: mesh_cfg })
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
            .map_err(CliError::Onboarding)?;

            if json {
                return render_json(&receipt);
            }
            return Ok(format!(
                "enrolled node_id={} epoch={} credential_key={} enabled={} hub_version={}\nNext: run `runnermesh mesh enable` or enable publishing in Desktop when ready.",
                receipt.node_id,
                receipt.session_epoch,
                receipt.credential_key,
                receipt.enabled,
                receipt.hub_version
            ));
        }
        MeshCliSubcommand::ViewerSetup { token_stdin } => {
            let url = hub_url.ok_or(CliError::Usage)?;
            let effective_key = credential_key
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .unwrap_or(crate::DEFAULT_MESH_VIEWER_CREDENTIAL_KEY);

            #[cfg(any(windows, unix))]
            let viewer_lease = crate::read_secret_from_console_or_stdin(
                "Enter read-only Hub viewer token (rmv_..., input hidden): ",
                token_stdin,
            )
            .map_err(CliError::Onboarding)?;
            #[cfg(not(any(windows, unix)))]
            let viewer_lease = {
                let _ = token_stdin;
                let stdin = std::io::stdin();
                crate::read_secret_from_reader(stdin.lock()).map_err(CliError::Onboarding)?
            };

            #[cfg(windows)]
            let store = crate::WindowsMeshCredentialStore;
            #[cfg(unix)]
            let store = crate::LinuxMeshCredentialStore;
            #[cfg(not(any(windows, unix)))]
            let store = crate::InMemoryMeshCredentialStore::with_write_failure();

            let cfg_path = crate::default_viewer_config_path().map_err(|code| {
                CliError::Onboarding(crate::MeshOnboardingError::InvalidInput(code))
            })?;
            let receipt = crate::import_viewer_credential(
                url,
                effective_key,
                allow_insecure_loopback,
                &viewer_lease,
                &store,
                |cfg| {
                    let mut merged = cfg.clone();
                    if let Ok(prev) = crate::load_viewer_config_file(&cfg_path) {
                        if prev.hub_url == merged.hub_url {
                            merged.manager_credential_key = prev.manager_credential_key;
                        }
                    }
                    crate::save_viewer_config_file(&cfg_path, &merged)
                },
            )
            .map_err(CliError::Onboarding)?;

            if json {
                return render_json(&receipt);
            }
            return Ok(format!(
                "viewer_configured hub_url={} credential_key={} hub_version={} nodes={}",
                receipt.hub_url, receipt.credential_key, receipt.hub_version, receipt.total_nodes
            ));
        }
        MeshCliSubcommand::ManagerSetup { token_stdin } => {
            let url = hub_url.ok_or(CliError::Usage)?;
            let effective_key = credential_key
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .unwrap_or(crate::DEFAULT_MESH_MANAGER_CREDENTIAL_KEY);

            #[cfg(any(windows, unix))]
            let manager_lease = crate::read_secret_from_console_or_stdin(
                "Enter Hub manager-control token (rmm_..., input hidden): ",
                token_stdin,
            )
            .map_err(CliError::Onboarding)?;
            #[cfg(not(any(windows, unix)))]
            let manager_lease = {
                let _ = token_stdin;
                let stdin = std::io::stdin();
                crate::read_secret_from_reader(stdin.lock()).map_err(CliError::Onboarding)?
            };

            #[cfg(windows)]
            let store = crate::WindowsMeshCredentialStore;
            #[cfg(unix)]
            let store = crate::LinuxMeshCredentialStore;
            #[cfg(not(any(windows, unix)))]
            let store = crate::InMemoryMeshCredentialStore::with_write_failure();

            let cfg_path = crate::default_viewer_config_path().map_err(|code| {
                CliError::Onboarding(crate::MeshOnboardingError::InvalidInput(code))
            })?;
            let receipt = crate::import_manager_credential(
                url,
                effective_key,
                allow_insecure_loopback,
                &manager_lease,
                &store,
                |normalized_url, key, allow_loopback| {
                    let mut merged =
                        crate::load_viewer_config_file(&cfg_path).unwrap_or_else(|_| {
                            crate::MeshViewerConfig {
                                hub_url: normalized_url.to_owned(),
                                credential_key: crate::DEFAULT_MESH_VIEWER_CREDENTIAL_KEY
                                    .to_owned(),
                                allow_insecure_loopback: allow_loopback,
                                manager_credential_key: None,
                            }
                        });
                    merged.hub_url = normalized_url.to_owned();
                    merged.allow_insecure_loopback = allow_loopback;
                    merged.manager_credential_key = Some(key.to_owned());
                    crate::save_viewer_config_file(&cfg_path, &merged)
                },
            )
            .map_err(CliError::Onboarding)?;

            if json {
                return render_json(&receipt);
            }
            return Ok(format!(
                "manager_configured hub_url={} manager_credential_key={} hub_version={} nodes={}",
                receipt.hub_url, receipt.credential_key, receipt.hub_version, receipt.total_nodes
            ));
        }
        MeshCliSubcommand::RemoteControl { enabled } => {
            let snap = request_snapshot(transport, AgentCommand::GetSnapshot)?;
            let mut next = snap.mesh_config.clone();
            next.remote_control_enabled = enabled;
            let updated =
                request_snapshot(transport, AgentCommand::SetMeshConfig { config: next })?;
            if json {
                return render_json(&updated.mesh_status);
            }
            let note = if enabled {
                "Local node remote-control consent ENABLED (local HardSafety and Zen overrides still take precedence)."
            } else {
                "Local node remote-control consent DISABLED (all remote commands will be rejected locally)."
            };
            return Ok(format!(
                "mesh_remote_control_enabled={} mesh_enabled={} node_id={}\n{note}",
                updated.mesh_config.remote_control_enabled,
                updated.mesh_config.enabled,
                updated.mesh_config.node_id.as_deref().unwrap_or("-")
            ));
        }
        MeshCliSubcommand::CoordinationToggle { enabled } => {
            let snap = request_snapshot(transport, AgentCommand::GetSnapshot)?;
            let mut next = snap.mesh_config.clone();
            next.coordination_enabled = enabled;
            let updated =
                request_snapshot(transport, AgentCommand::SetMeshConfig { config: next })?;
            if json {
                return render_json(&updated.mesh_status);
            }
            let note = if enabled {
                "Local node v0.5 dynamic capacity coordination ENABLED (local HardSafety, Zen, manual mode, and Auto protection still prevail)."
            } else {
                "Local node v0.5 dynamic capacity coordination DISABLED (Hub coordination hints will be rejected locally)."
            };
            return Ok(format!(
                "mesh_coordination_enabled={} remote_control_enabled={} mesh_enabled={} node_id={}\n{note}",
                updated.mesh_config.coordination_enabled,
                updated.mesh_config.remote_control_enabled,
                updated.mesh_config.enabled,
                updated.mesh_config.node_id.as_deref().unwrap_or("-")
            ));
        }
        MeshCliSubcommand::Enable | MeshCliSubcommand::Disable => {
            let enable = matches!(subcommand, MeshCliSubcommand::Enable);
            let snap = request_snapshot(transport, AgentCommand::GetSnapshot)?;
            let mut next = snap.mesh_config.clone();
            next.enabled = enable;
            let updated =
                request_snapshot(transport, AgentCommand::SetMeshConfig { config: next })?;
            if json {
                return render_json(&updated.mesh_status);
            }
            let note = if enable {
                "Outbound Mesh publishing enabled."
            } else {
                "Outbound Mesh publishing disabled locally (remote Hub credential is NOT revoked; Hub admin may run `runnermesh-hub revoke-node` if revoking access)."
            };
            return Ok(format!(
                "mesh_enabled={} state={:?} node_id={}\n{note}",
                updated.mesh_config.enabled,
                updated.mesh_status.state,
                updated.mesh_config.node_id.as_deref().unwrap_or("-")
            ));
        }
        MeshCliSubcommand::DeleteCredential => {
            let key = credential_key.ok_or(CliError::Usage)?;
            crate::validate_owned_mesh_credential_key(key).map_err(|code| {
                CliError::Onboarding(crate::MeshOnboardingError::InvalidInput(code))
            })?;
            #[cfg(windows)]
            let deleted = {
                use crate::MeshCredentialStore;
                crate::WindowsMeshCredentialStore
                    .delete_secret(key)
                    .map_err(|code| {
                        CliError::Onboarding(crate::MeshOnboardingError::InvalidInput(code))
                    })?
            };
            #[cfg(unix)]
            let deleted = {
                use crate::MeshCredentialStore;
                crate::LinuxMeshCredentialStore
                    .delete_secret(key)
                    .map_err(|code| {
                        CliError::Onboarding(crate::MeshOnboardingError::InvalidInput(code))
                    })?
            };
            #[cfg(not(any(windows, unix)))]
            let deleted = false;
            if json {
                return render_json(&serde_json::json!({
                    "credential_key": key,
                    "deleted_local": deleted,
                    "remote_revoked": false,
                }));
            }
            return Ok(format!(
                "credential_key={key} deleted_local={deleted} remote_revoked=false\nNote: deleting the local OS credential does not revoke the token on the Hub. Ask the Hub administrator to run `runnermesh-hub revoke-token` or `revoke-node`."
            ));
        }
        _ => {}
    }

    let saved = load_saved_viewer_defaults();
    let effective_url = hub_url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .unwrap_or(saved.hub_url.trim());
    if effective_url.is_empty() {
        return Err(CliError::Usage);
    }
    let effective_loopback = allow_insecure_loopback || saved.allow_insecure_loopback;
    let client =
        crate::MeshHttpClient::new(effective_url, effective_loopback).map_err(CliError::Mesh)?;
    match subcommand {
        MeshCliSubcommand::Health => {
            let health = client.health().map_err(CliError::Mesh)?;
            if json {
                render_json(&health)
            } else {
                Ok(format!(
                    "hub_status={} schema_v={}",
                    health.status, health.schema_version
                ))
            }
        }
        MeshCliSubcommand::Version => {
            let lease = resolve_mesh_cli_viewer_token(credential_key)?;
            let version = client.version(&lease).map_err(CliError::Mesh)?;
            if json {
                render_json(&version)
            } else {
                Ok(format!(
                    "hub_version={} commit={} protocol_v={}",
                    version.version, version.commit, version.protocol_schema_version
                ))
            }
        }
        MeshCliSubcommand::Nodes { limit, offset } => {
            let lease = resolve_mesh_cli_viewer_token(credential_key)?;
            let list = client
                .list_nodes(&lease, limit, offset)
                .map_err(CliError::Mesh)?;
            if json {
                render_json(&list)
            } else {
                let mut lines = vec![format!(
                    "nodes total={} online={} stale={} offline={} unknown={} fresh_idle_admitted={} fresh_busy={} fresh_unknown={}",
                    list.summary.total_nodes,
                    list.summary.online_nodes,
                    list.summary.stale_nodes,
                    list.summary.offline_nodes,
                    list.summary.unknown_nodes,
                    list.summary.fresh_admitted_idle_runners,
                    list.summary.fresh_busy_runners,
                    list.summary.fresh_unknown_runners
                )];
                for node in &list.nodes {
                    lines.push(format!(
                        "- {} alias={} presence={:?} age_s={:?} runners={}",
                        node.node_id,
                        node.display_alias.as_deref().unwrap_or("-"),
                        node.presence,
                        node.age_seconds,
                        node.latest_snapshot
                            .as_ref()
                            .map(|s| s.runners.len())
                            .unwrap_or(0)
                    ));
                }
                Ok(lines.join("\n"))
            }
        }
        MeshCliSubcommand::NodeDetail { node_id } => {
            let lease = resolve_mesh_cli_viewer_token(credential_key)?;
            let view = client.get_node(&lease, &node_id).map_err(CliError::Mesh)?;
            if json {
                render_json(&view)
            } else {
                Ok(format!(
                    "node={} alias={} presence={:?} epoch={} seq={} age_s={:?}",
                    view.node_id,
                    view.display_alias.as_deref().unwrap_or("-"),
                    view.presence,
                    view.current_session_epoch,
                    view.last_sequence,
                    view.age_seconds
                ))
            }
        }
        MeshCliSubcommand::NodeHistory { node_id, limit } => {
            let lease = resolve_mesh_cli_viewer_token(credential_key)?;
            let hist = client
                .get_node_history(&lease, &node_id, limit, None)
                .map_err(CliError::Mesh)?;
            if json {
                render_json(&hist)
            } else {
                let mut lines = vec![format!(
                    "node={} history_points={} retention_h={:?} max_rows={:?}",
                    hist.node_id,
                    hist.points.len(),
                    hist.retention_hours,
                    hist.max_history_per_node
                )];
                for pt in &hist.points {
                    lines.push(format!(
                        "- ts={} seq={} health={:?} mode={} activity={} allow={} busy={} admitted_idle={}",
                        pt.received_at_unix_ms,
                        pt.sequence,
                        pt.health,
                        pt.user_mode,
                        pt.effective_activity,
                        pt.allow_new_work,
                        pt.runners_busy,
                        pt.runners_admitted_idle
                    ));
                }
                Ok(lines.join("\n"))
            }
        }
        MeshCliSubcommand::CoordinationStatus { limit } => {
            let lease = resolve_mesh_cli_viewer_token(credential_key)
                .or_else(|_| resolve_mesh_cli_manager_token(credential_key))?;
            let status = client
                .get_coordination_status(&lease, limit)
                .map_err(CliError::Mesh)?;
            if json {
                render_json(&status)
            } else {
                Ok(format!(
                    "coordination enabled={} target_warm={} eligible_nodes={} admitted_idle={} busy={} warm_gap={} planned={} reason={}",
                    status.policy.enabled,
                    status.policy.target_warm_admitted_runners,
                    status.evaluation.eligible_nodes,
                    status.evaluation.admitted_idle_runners,
                    status.evaluation.busy_runners,
                    status.evaluation.warm_gap,
                    status.evaluation.planned_actions.len(),
                    status.evaluation.summary_reason
                ))
            }
        }
        MeshCliSubcommand::CoordinationEvaluate { dry_run } => {
            let lease = resolve_mesh_cli_manager_token(credential_key)?;
            let resp = client
                .evaluate_coordination(&lease, dry_run)
                .map_err(CliError::Mesh)?;
            if json {
                render_json(&resp)
            } else {
                Ok(format!(
                    "coordination dry_run={} warm_gap={} planned={} emitted={} reason={}",
                    resp.evaluation.dry_run,
                    resp.evaluation.warm_gap,
                    resp.evaluation.planned_actions.len(),
                    resp.emitted_command_ids.len(),
                    resp.evaluation.summary_reason
                ))
            }
        }
        MeshCliSubcommand::CoordinationSetPolicy { policy } => {
            let lease = resolve_mesh_cli_manager_token(credential_key)?;
            let saved = client
                .update_coordination_policy(&lease, &policy)
                .map_err(CliError::Mesh)?;
            if json {
                render_json(&saved)
            } else {
                Ok(format!(
                    "coordination_policy_saved enabled={} target_warm={} cooldown={}s lease_ttl={}s max_per_hour={} max_cpu={}%",
                    saved.enabled,
                    saved.target_warm_admitted_runners,
                    saved.min_switch_cooldown_secs,
                    saved.lease_ttl_secs,
                    saved.max_commands_per_hour,
                    saved.max_host_cpu_percent
                ))
            }
        }
        MeshCliSubcommand::SendCommand {
            node_id,
            kind,
            ttl_secs,
            expected_policy_revision,
            idempotency_key,
        } => {
            let lease = resolve_mesh_cli_manager_token(credential_key)?;
            let req = runnermesh_protocol::CreateRemoteCommandRequest {
                schema_version: runnermesh_protocol::MESH_PROTOCOL_SCHEMA_VERSION,
                kind,
                ttl_secs,
                idempotency_key,
                expected_policy_revision,
            };
            let record = client
                .create_remote_command(&lease, &node_id, &req)
                .map_err(CliError::Mesh)?;
            if json {
                render_json(&record)
            } else {
                Ok(format!(
                    "command_id={} target_node_id={} status={:?} expires_at={}",
                    record.command_id,
                    record.target_node_id,
                    record.status,
                    record.expires_at_unix_ms
                ))
            }
        }
        MeshCliSubcommand::ListCommands { node_id, limit } => {
            let lease = resolve_mesh_cli_viewer_token(credential_key)
                .or_else(|_| resolve_mesh_cli_manager_token(credential_key))?;
            let list = client
                .list_node_commands(&lease, &node_id, limit)
                .map_err(CliError::Mesh)?;
            if json {
                render_json(&list)
            } else {
                let mut lines = vec![format!(
                    "node={} commands={}",
                    list.node_id,
                    list.commands.len()
                )];
                for c in &list.commands {
                    lines.push(format!(
                        "- {} status={:?} reason={} obs_rev={:?} obs_mode={}",
                        c.command_id,
                        c.status,
                        c.result_reason_code.as_deref().unwrap_or("-"),
                        c.observed_policy_revision,
                        c.observed_user_mode.as_deref().unwrap_or("-")
                    ));
                }
                Ok(lines.join("\n"))
            }
        }
        MeshCliSubcommand::DemandSignal {
            queued_jobs,
            source_id,
            ttl_secs,
            capability_tags,
        } => {
            let lease = resolve_mesh_cli_manager_token(credential_key)?;
            let req = runnermesh_protocol::DemandSignalRequest {
                schema_version: runnermesh_protocol::MESH_PROTOCOL_SCHEMA_VERSION,
                queued_jobs,
                capability_tags,
                ttl_secs,
                source_id,
            };
            let resp = client
                .submit_demand_signal(&lease, &req)
                .map_err(CliError::Mesh)?;
            if json {
                render_json(&resp)
            } else {
                Ok(format!(
                    "demand_signal_recorded source_id={} queued_jobs={} active_signals={} effective_queued_jobs={}",
                    resp.signal.source_id,
                    resp.signal.queued_jobs,
                    resp.active_signals,
                    resp.effective_queued_jobs
                ))
            }
        }
        MeshCliSubcommand::Metrics => {
            let lease = resolve_mesh_cli_viewer_token(credential_key)
                .or_else(|_| resolve_mesh_cli_manager_token(credential_key))?;
            client.fetch_metrics(&lease).map_err(CliError::Mesh)
        }
        MeshCliSubcommand::Insights => {
            let lease = resolve_mesh_cli_viewer_token(credential_key)
                .or_else(|_| resolve_mesh_cli_manager_token(credential_key))?;
            let resp = client.get_fleet_insights(&lease).map_err(CliError::Mesh)?;
            if json {
                render_json(&resp)
            } else {
                Ok(render_fleet_insights_text(&resp))
            }
        }
        MeshCliSubcommand::AlertsStatus => {
            let lease = resolve_mesh_cli_viewer_token(credential_key)
                .or_else(|_| resolve_mesh_cli_manager_token(credential_key))?;
            let resp = client.get_alert_status(&lease).map_err(CliError::Mesh)?;
            if json {
                render_json(&resp)
            } else {
                Ok(format!(
                    "mesh alerts enabled={} configured={} signing={} cooldown={}s sent={} failed={} suppressed={}",
                    resp.enabled,
                    resp.endpoint_configured,
                    resp.signing_enabled,
                    resp.cooldown_secs,
                    resp.sent_total,
                    resp.failed_total,
                    resp.suppressed_cooldown_total
                ))
            }
        }
        MeshCliSubcommand::AlertsTest => {
            let lease = resolve_mesh_cli_manager_token(credential_key)?;
            let resp = client.send_test_alert(&lease).map_err(CliError::Mesh)?;
            if json {
                render_json(&resp)
            } else {
                Ok(format!(
                    "mesh alerts test sent={} failed={} last_error={}",
                    resp.sent_total,
                    resp.failed_total,
                    resp.last_error_code.as_deref().unwrap_or("none")
                ))
            }
        }
        MeshCliSubcommand::InitIdentity { .. }
        | MeshCliSubcommand::Register { .. }
        | MeshCliSubcommand::ViewerSetup { .. }
        | MeshCliSubcommand::ManagerSetup { .. }
        | MeshCliSubcommand::Enable
        | MeshCliSubcommand::Disable
        | MeshCliSubcommand::RemoteControl { .. }
        | MeshCliSubcommand::CoordinationToggle { .. }
        | MeshCliSubcommand::DeleteCredential => unreachable!(),
    }
}

/// CLI failures are either input validation, typed Agent rejections, or a
/// local transport failure. No failure is presented as invented runner state.
#[derive(Debug)]
pub enum CliError {
    Usage,
    InvalidMode(crate::ParseUserModeError),
    InvalidProbeId(&'static str),
    Transport(IpcTransportError),
    AgentRejected(crate::ReasonCode),
    ResponseCorrelation { expected: u64, received: u64 },
    UnexpectedResponse(&'static str),
    Json(serde_json::Error),
    Mesh(crate::MeshClientError),
    Onboarding(crate::MeshOnboardingError),
    WorkflowAudit(String),
    WorkflowAuditFailed(String),
    WorkflowInit(String),
    RunnerSetup(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage => formatter.write_str(
                "usage: status [--json] | doctor [--json] | insights [--json] | mode <mode> | zen <on|off> | probe <list|enable|disable> | runner status | runners <list|discover|inspect|enroll|enable|disable|reconcile|forget|status|onboarding|setup> | budget <status|set|reset> [--json] | workflow <audit [path] [--fix-hint] | init [--preset oss-dual-track|demand-bridge|all] [--output-dir <dir>] [--force]> [--json] | update check [--channel-url <url>] [--json] | mesh <init-identity|register|viewer-setup|manager-setup|enable|disable|remote-control <enable|disable>|coordination <enable|disable|status|dry-run|evaluate|set-policy>|demand-signal|metrics|insights|delete-credential|health|version|nodes|node|history|command|commands> [--hub-url <url>] [--credential-key <key>] [--json] | version",
            ),
            Self::InvalidMode(error) => write!(formatter, "invalid mode: {error}"),
            Self::InvalidProbeId(error) => write!(formatter, "invalid probe ID: {error}"),
            Self::Transport(error) => write!(formatter, "Agent IPC unavailable: {error}"),
            Self::AgentRejected(reason_code) => write!(formatter, "Agent rejected command: {reason_code}"),
            Self::ResponseCorrelation { expected, received } => {
                write!(formatter, "Agent response {received} did not match request {expected}")
            }
            Self::UnexpectedResponse(expected) => write!(formatter, "Agent returned {expected}"),
            Self::Json(error) => write!(formatter, "could not render JSON: {error}"),
            Self::Mesh(error) => write!(formatter, "Mesh Hub request failed: {error}"),
            Self::Onboarding(error) => write!(formatter, "Mesh onboarding failed: {error}"),
            Self::WorkflowAudit(error) => write!(formatter, "workflow audit failed: {error}"),
            Self::WorkflowAuditFailed(report) => write!(formatter, "{report}"),
            Self::WorkflowInit(error) => write!(formatter, "workflow init failed: {error}"),
            Self::RunnerSetup(error) => write!(formatter, "runner setup failed: {error}"),
        }
    }
}

impl std::error::Error for CliError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidMode(error) => Some(error),
            Self::Transport(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Mesh(error) => Some(error),
            Self::Onboarding(error) => Some(error),
            Self::Usage
            | Self::InvalidProbeId(_)
            | Self::AgentRejected(_)
            | Self::ResponseCorrelation { .. }
            | Self::UnexpectedResponse(_)
            | Self::WorkflowAudit(_)
            | Self::WorkflowAuditFailed(_)
            | Self::WorkflowInit(_)
            | Self::RunnerSetup(_) => None,
        }
    }
}

fn request_snapshot(
    transport: &impl AgentTransport,
    command: AgentCommand,
) -> Result<AgentSnapshot, CliError> {
    let response = send(transport, command)?;
    match response {
        AgentResponse::Snapshot(snapshot) | AgentResponse::Accepted { snapshot } => Ok(snapshot),
        AgentResponse::Rejected { reason_code } => Err(CliError::AgentRejected(reason_code)),
        AgentResponse::Doctor(_)
        | AgentResponse::Runners(_)
        | AgentResponse::RunnerLocations(_)
        | AgentResponse::RunnerInventory(_)
        | AgentResponse::InventoryStatuses(_)
        | AgentResponse::OwnerAuthorization(_)
        | AgentResponse::AutoPolicySimulation(_)
        | AgentResponse::NodeSnapshot(_)
        | AgentResponse::RunnerOnboarding(_)
        | AgentResponse::LocalInsights(_) => Err(CliError::UnexpectedResponse(
            "a doctor/runners/owner-auth response for a snapshot command",
        )),
    }
}

fn request_runners(
    transport: &impl AgentTransport,
    command: AgentCommand,
) -> Result<crate::RunnerCommandReport, CliError> {
    match send(transport, command)? {
        AgentResponse::Runners(report) => Ok(report),
        AgentResponse::Rejected { reason_code } => Err(CliError::AgentRejected(reason_code)),
        AgentResponse::Snapshot(_)
        | AgentResponse::Accepted { .. }
        | AgentResponse::Doctor(_)
        | AgentResponse::RunnerLocations(_)
        | AgentResponse::RunnerInventory(_)
        | AgentResponse::InventoryStatuses(_)
        | AgentResponse::OwnerAuthorization(_)
        | AgentResponse::AutoPolicySimulation(_)
        | AgentResponse::NodeSnapshot(_)
        | AgentResponse::RunnerOnboarding(_)
        | AgentResponse::LocalInsights(_) => Err(CliError::UnexpectedResponse(
            "a non-runners response for a runners command",
        )),
    }
}

fn request_runner_onboarding(
    transport: &impl AgentTransport,
) -> Result<crate::RunnerOnboardingReport, CliError> {
    match send(transport, AgentCommand::GetRunnerOnboarding)? {
        AgentResponse::RunnerOnboarding(report) => Ok(report),
        AgentResponse::Rejected { reason_code } => Err(CliError::AgentRejected(reason_code)),
        AgentResponse::Snapshot(_)
        | AgentResponse::Accepted { .. }
        | AgentResponse::Doctor(_)
        | AgentResponse::Runners(_)
        | AgentResponse::RunnerLocations(_)
        | AgentResponse::RunnerInventory(_)
        | AgentResponse::InventoryStatuses(_)
        | AgentResponse::OwnerAuthorization(_)
        | AgentResponse::AutoPolicySimulation(_)
        | AgentResponse::NodeSnapshot(_)
        | AgentResponse::LocalInsights(_) => Err(CliError::UnexpectedResponse(
            "a non-onboarding response for a runners onboarding command",
        )),
    }
}

fn request_local_insights(
    transport: &impl AgentTransport,
) -> Result<crate::LocalInsightsSummary, CliError> {
    match send(transport, AgentCommand::GetLocalInsights)? {
        AgentResponse::LocalInsights(summary) => Ok(summary),
        AgentResponse::Rejected { reason_code } => Err(CliError::AgentRejected(reason_code)),
        AgentResponse::Snapshot(_)
        | AgentResponse::Accepted { .. }
        | AgentResponse::Doctor(_)
        | AgentResponse::Runners(_)
        | AgentResponse::RunnerLocations(_)
        | AgentResponse::RunnerInventory(_)
        | AgentResponse::InventoryStatuses(_)
        | AgentResponse::OwnerAuthorization(_)
        | AgentResponse::AutoPolicySimulation(_)
        | AgentResponse::NodeSnapshot(_)
        | AgentResponse::RunnerOnboarding(_) => Err(CliError::UnexpectedResponse(
            "a non-insights response for an insights command",
        )),
    }
}

fn render_fleet_insights_text(resp: &runnermesh_protocol::FleetInsightsResponse) -> String {
    let mut lines = vec![format!(
        "mesh insights nodes={} (online={} stale={} offline={})",
        resp.total_registered_nodes, resp.online_nodes, resp.stale_nodes, resp.offline_nodes
    )];
    if !resp.nodes_by_environment.is_empty() {
        let envs: Vec<String> = resp
            .nodes_by_environment
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        lines.push(format!("environments {}", envs.join(", ")));
    }
    let fmt_win = |label: &str, w: &runnermesh_protocol::FleetInsightsWindow| {
        let ratio = w
            .busy_sample_ratio_percent
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "n/a".to_owned());
        format!(
            "{label} samples={} reporting_nodes={} busy_samples={} ({ratio}) avg_busy={:.2} avg_admitted_idle={:.2}",
            w.snapshot_samples,
            w.unique_reporting_nodes,
            w.busy_runner_samples,
            f64::from(w.avg_busy_x100) / 100.0,
            f64::from(w.avg_admitted_idle_x100) / 100.0
        )
    };
    let fmt_coord = |label: &str, c: &runnermesh_protocol::FleetCoordinationInsights| {
        let deficit = c
            .warm_deficit_ratio_percent
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "n/a".to_owned());
        format!(
            "{label} evals={} warm_deficit={} ({deficit}) emitted={} rate_limited={}",
            c.evaluations_total,
            c.warm_deficit_evaluations,
            c.commands_emitted_total,
            c.rate_limited_evaluations
        )
    };
    lines.push(fmt_win("window_24h", &resp.window_24h));
    lines.push(fmt_win("window_7d", &resp.window_7d));
    lines.push(fmt_coord("coordination_24h", &resp.coordination_24h));
    lines.push(fmt_coord("coordination_7d", &resp.coordination_7d));
    lines.join("\n")
}

fn request_doctor(transport: &impl AgentTransport) -> Result<DoctorReport, CliError> {
    let response = send(transport, AgentCommand::RunDoctor)?;
    match response {
        AgentResponse::Doctor(report) => Ok(report),
        AgentResponse::Rejected { reason_code } => Err(CliError::AgentRejected(reason_code)),
        AgentResponse::Snapshot(_)
        | AgentResponse::Accepted { .. }
        | AgentResponse::Runners(_)
        | AgentResponse::RunnerLocations(_)
        | AgentResponse::RunnerInventory(_)
        | AgentResponse::InventoryStatuses(_)
        | AgentResponse::OwnerAuthorization(_)
        | AgentResponse::AutoPolicySimulation(_)
        | AgentResponse::NodeSnapshot(_)
        | AgentResponse::RunnerOnboarding(_)
        | AgentResponse::LocalInsights(_) => Err(CliError::UnexpectedResponse(
            "a snapshot/runners/owner-auth response for a doctor command",
        )),
    }
}

fn send(transport: &impl AgentTransport, command: AgentCommand) -> Result<AgentResponse, CliError> {
    const REQUEST_ID: u64 = 1;
    let response = transport
        .call(IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: REQUEST_ID,
            command,
        })
        .map_err(CliError::Transport)?;
    if response.request_id != REQUEST_ID {
        return Err(CliError::ResponseCorrelation {
            expected: REQUEST_ID,
            received: response.request_id,
        });
    }
    match response.body {
        IpcResponseBody::Success(response) => Ok(*response),
        IpcResponseBody::Failure(error) => Err(CliError::AgentRejected(error.reason_code)),
    }
}

fn render_json<T: serde::Serialize>(value: &T) -> Result<String, CliError> {
    serde_json::to_string_pretty(value).map_err(CliError::Json)
}

fn render_snapshot_text_with(snapshot: &AgentSnapshot, diagnostic: bool) -> String {
    let github = snapshot
        .links
        .iter()
        .find(|link| link.kind == LinkKind::GithubActions)
        .map(|link| link.state)
        .unwrap_or(LinkState::Unknown);
    let achieved = snapshot
        .achieved_node_state
        .map(|state| state.to_string())
        .unwrap_or_else(|| "TRANSITIONAL".to_owned());
    let admission_reason = snapshot
        .admission_control
        .reason_code
        .as_ref()
        .map(|reason| reason.as_str())
        .unwrap_or("none");
    let mut text = format!(
        "Agent: {}\nDesired capacity: {} · {}\nAchieved capacity: {}\nAdmission control: {} · {} · {}\nRunner: {}\nGitHub: {}\nZen: {}",
        snapshot.health,
        snapshot.desired_node_state,
        snapshot.user_mode,
        achieved,
        snapshot.admission_control.lifecycle,
        admission_reason,
        if snapshot.admission_control.active_bound_worker {
            "worker-active"
        } else {
            "worker-absent"
        },
        snapshot.runner_phase,
        github,
        snapshot.zen
    );
    if diagnostic {
        text.push_str(&format!(
            "\nDiagnostic: schema_version={} auto_idle_seconds={} probes={}",
            snapshot.schema_version,
            snapshot.auto_idle_threshold_seconds,
            snapshot.probes.len()
        ));
    }
    text
}

pub fn render_snapshot_text(snapshot: &AgentSnapshot) -> String {
    render_snapshot_text_with(snapshot, false)
}

pub fn render_snapshot_diagnostic_text(snapshot: &AgentSnapshot) -> String {
    render_snapshot_text_with(snapshot, true)
}

fn render_doctor_text_with(report: &DoctorReport, diagnostic: bool) -> String {
    let mut output = if diagnostic {
        String::from("Doctor (Diagnostic mode):")
    } else {
        String::from("Doctor:")
    };
    for check in &report.checks {
        output.push_str(&format!("\n- {}: {}", check.id, check.status));
        if let Some(reason_code) = &check.reason_code {
            output.push_str(&format!(" ({reason_code})"));
        }
        if let Some(hint) = &check.remediation_hint {
            output.push_str(&format!("\n  hint: {hint}"));
        }
    }
    output
}

pub fn render_doctor_text(report: &DoctorReport) -> String {
    render_doctor_text_with(report, false)
}

pub fn render_doctor_diagnostic_text(report: &DoctorReport) -> String {
    render_doctor_text_with(report, true)
}

fn render_probe_list(snapshot: &AgentSnapshot) -> String {
    let mut output = String::from("Probes:");
    for probe in &snapshot.probes {
        let enabled = if probe.enabled { "enabled" } else { "disabled" };
        output.push_str(&format!(
            "\n- {}: {enabled}, {}",
            probe.id, probe.runtime_state
        ));
    }
    output
}

fn render_runner_status(snapshot: &AgentSnapshot) -> String {
    let achieved = snapshot
        .achieved_node_state
        .map(|state| state.to_string())
        .unwrap_or_else(|| "TRANSITIONAL".to_owned());
    let reason = snapshot
        .admission_control
        .reason_code
        .as_ref()
        .map(|reason| reason.as_str())
        .unwrap_or("none");
    format!(
        "Runner: {}\nDesired capacity: {}\nAchieved capacity: {}\nAdmission control: {} ({})\nPolicy reason: {}",
        snapshot.runner_phase,
        snapshot.desired_node_state,
        achieved,
        snapshot.admission_control.lifecycle,
        reason,
        snapshot.admission.reason_code
    )
}

fn render_runners_text(report: &crate::RunnerCommandReport) -> String {
    let mut lines = vec![format!(
        "runners read_only={} prepare_only={} applied={} discovered={} collisions={} partial_failure={}",
        report.read_only,
        report.prepare_only,
        report.applied,
        report.discovered_keys.len(),
        report.same_scope_collisions,
        report.partial_failure
    )];
    if let Some(reason) = &report.reason_code {
        lines.push(format!("reason: {reason}"));
    }
    if let Some(aggregate) = &report.resource_aggregate {
        lines.push(crate::format_resource_estimate(aggregate, false));
    }
    for record in &report.records {
        let item = match record.item_applied {
            Some(true) => "applied",
            Some(false) => "failed",
            None => "pending",
        };
        lines.push(format!(
            "- {} id={} enabled={} presentation={:?} state={:?} backend={} item={}",
            record.local_runner_key,
            record.runner_id,
            record.desired_enabled,
            record.presentation_status,
            record.enrollment_state,
            record.backend_kind,
            item
        ));
        if let Some(reason) = &record.item_reason_code {
            lines.push(format!("  item_reason: {reason}"));
        }
    }
    for key in &report.discovered_keys {
        lines.push(format!("discovered: {key}"));
    }
    for candidate in &report.discovered_candidates {
        let refusal = candidate.refusal_reason.as_deref().unwrap_or("none");
        lines.push(format!(
            "candidate: {} backend={} disposition={} eligible={} collision={} refusal={}",
            candidate.local_discovery_key,
            candidate.backend_kind,
            candidate.disposition,
            candidate.enrollment_eligible,
            candidate.same_scope_collision,
            refusal
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{
        execute_cli, parse_cli, render_doctor_diagnostic_text, render_doctor_text,
        render_runner_status, render_runners_text, render_snapshot_diagnostic_text,
        render_snapshot_text, AgentTransport, CliCommand, CliError,
    };
    use crate::{
        AdmissionControlSnapshot, AdmissionDecision, AdmissionLifecycleState,
        AdmissionSelectorState, AgentCommand, AgentHealth, AgentResponse, AgentSnapshot,
        BuildProvenance, DesiredAdmissionState, DoctorCheck, DoctorReport, DoctorStatus,
        ExactRunnerIdentityState, IpcRequest, IpcResponse, IpcResponseBody, IpcTransportError,
        LinkKind, LinkSnapshot, LinkState, NodeState, ProbeId, ProbeRuntimeState, ProbeSnapshot,
        ReasonCode, ReservedLabelOwnershipState, RunnerPhase, UiPreferences, UserMode, ZenOverride,
        IPC_PROTOCOL_VERSION,
    };

    #[test]
    fn parser_maps_the_required_commands_to_stable_vocabulary() {
        assert_eq!(
            parse_cli(&arguments(["mode", "force-ci"])).unwrap(),
            CliCommand::Mode {
                mode: UserMode::ForceCi
            }
        );
        assert_eq!(
            parse_cli(&arguments(["zen", "on"])).unwrap(),
            CliCommand::Zen {
                zen: ZenOverride::Enabled
            }
        );
        assert_eq!(
            parse_cli(&arguments(["probe", "disable", "steam-game"])).unwrap(),
            CliCommand::ProbeEnabled {
                probe_id: ProbeId::new("steam-game").unwrap(),
                enabled: false,
            }
        );
        assert!(parse_cli(&arguments(["mode", "ForceCi"])).is_err());
        assert!(parse_cli(&arguments(["status", "--pretty"])).is_err());
        assert_eq!(
            parse_cli(&arguments(["runners", "list", "--json"])).unwrap(),
            CliCommand::Runners {
                command: AgentCommand::RunnersList,
                json: true,
            }
        );
        assert_eq!(
            parse_cli(&arguments([
                "runners",
                "disable",
                "key-a",
                "--when-idle",
                "--prepare"
            ]))
            .unwrap(),
            CliCommand::Runners {
                command: AgentCommand::RunnersDisable {
                    local_runner_key: "key-a".to_owned(),
                    when_idle: true,
                    prepare_only: true,
                },
                json: false,
            }
        );
    }

    #[test]
    fn text_status_explains_desired_withdrawal_blocked_and_unachieved_state() {
        let mut snapshot = snapshot();
        snapshot.admission_control = AdmissionControlSnapshot {
            desired: DesiredAdmissionState::Drained,
            lifecycle: AdmissionLifecycleState::WithdrawalBlocked,
            selector: AdmissionSelectorState::Present,
            exact_runner_identity: ExactRunnerIdentityState::Verified,
            reserved_label_ownership: ReservedLabelOwnershipState::Verified,
            active_bound_worker: true,
            reason_code: Some(ReasonCode::new("admission-api-unavailable").unwrap()),
            retry: None,
        };

        for text in [
            render_snapshot_text(&snapshot),
            render_runner_status(&snapshot),
        ] {
            assert!(text.contains("Desired capacity: DRAINED"));
            assert!(text.contains("Achieved capacity: TRANSITIONAL"));
            assert!(text.contains("WITHDRAWAL_BLOCKED"));
            assert!(text.contains("admission-api-unavailable"));
        }
    }

    #[test]
    fn status_and_doctor_json_render_authoritative_machine_contracts() {
        let status_transport = FakeTransport::with_response(AgentResponse::Snapshot(snapshot()));
        let output =
            execute_cli(&arguments(["status", "--json"]), &status_transport, "0.0.0").unwrap();
        assert_eq!(
            serde_json::from_str::<AgentSnapshot>(&output).unwrap(),
            snapshot()
        );
        assert_eq!(status_transport.requests(), vec![AgentCommand::GetSnapshot]);

        let report = DoctorReport {
            checks: vec![DoctorCheck {
                id: ReasonCode::new("agent-health").unwrap(),
                status: DoctorStatus::Pass,
                reason_code: None,
                remediation_hint: None,
            }],
        };
        let doctor_transport = FakeTransport::with_response(AgentResponse::Doctor(report.clone()));
        let output =
            execute_cli(&arguments(["doctor", "--json"]), &doctor_transport, "0.0.0").unwrap();
        assert_eq!(
            serde_json::from_str::<DoctorReport>(&output).unwrap(),
            report
        );
        assert_eq!(doctor_transport.requests(), vec![AgentCommand::RunDoctor]);
    }

    #[test]
    fn runners_json_renders_faithful_machine_contract_and_respects_prepare_flags() {
        use crate::{
            DiscoveredCandidateView, EnrollmentState, RunnerCommandReport,
            RunnerPresentationStatus, RunnerRecordView,
        };

        let sample_report = RunnerCommandReport {
            schema_version: 1,
            read_only: false,
            prepare_only: true,
            applied: false,
            reason_code: Some(ReasonCode::new("runners-dry-run-prepared").unwrap()),
            records: vec![RunnerRecordView {
                local_runner_key: "runner-test".to_owned(),
                runner_id: 101,
                expected_runner_name: "test-runner".to_owned(),
                desired_enabled: true,
                enrollment_state: EnrollmentState::Enrolled,
                managed_admission: true,
                backend_kind: "user-session".to_owned(),
                presentation_status: RunnerPresentationStatus::Enabled,
                memory_samples: Vec::new(),
                resource_samples: Vec::new(),
                item_applied: Some(true),
                item_reason_code: None,
                observation: None,
                credential_ref_key: None,
            }],
            discovered_keys: vec!["disc-1".to_owned()],
            same_scope_collisions: 0,
            resource_aggregate: None,
            partial_failure: false,
            discovered_candidates: vec![DiscoveredCandidateView {
                local_discovery_key: "disc-1".to_owned(),
                backend_kind: "user-session".to_owned(),
                disposition: "OBSERVED_ONLY".to_owned(),
                refusal_reason: None,
                enrollment_eligible: true,
                same_scope_collision: false,
            }],
        };

        // Test runners status --json
        let transport = FakeTransport::with_response(AgentResponse::Runners(sample_report.clone()));
        let output = execute_cli(
            &arguments(["runners", "status", "--json"]),
            &transport,
            "0.1.0",
        )
        .unwrap();
        let deserialized: RunnerCommandReport = serde_json::from_str(&output).unwrap();
        assert_eq!(deserialized, sample_report);
        assert_eq!(
            transport.requests(),
            vec![AgentCommand::RunnersStatus {
                local_runner_key: None,
            }]
        );

        // Test runners list --json
        let transport_list =
            FakeTransport::with_response(AgentResponse::Runners(sample_report.clone()));
        let output_list = execute_cli(
            &arguments(["runners", "list", "--json"]),
            &transport_list,
            "0.1.0",
        )
        .unwrap();
        assert_eq!(
            serde_json::from_str::<RunnerCommandReport>(&output_list).unwrap(),
            sample_report
        );
        assert_eq!(transport_list.requests(), vec![AgentCommand::RunnersList]);

        // Test runners enroll with --prepare
        let transport_enroll =
            FakeTransport::with_response(AgentResponse::Runners(sample_report.clone()));
        execute_cli(
            &arguments(["runners", "enroll", "runner-test", "--prepare"]),
            &transport_enroll,
            "0.1.0",
        )
        .unwrap();
        assert_eq!(
            transport_enroll.requests(),
            vec![AgentCommand::RunnersEnroll {
                local_runner_key: "runner-test".to_owned(),
                prepare_only: true,
            }]
        );

        let transport_configure =
            FakeTransport::with_response(AgentResponse::Runners(sample_report.clone()));
        execute_cli(
            &arguments([
                "runners",
                "configure-admission",
                "runner-test",
                "--managed-admission",
                "on",
                "--credential-key",
                "fixture-admission",
                "--prepare",
                "--json",
            ]),
            &transport_configure,
            "0.1.0",
        )
        .unwrap();
        assert_eq!(
            transport_configure.requests(),
            vec![AgentCommand::RunnersConfigureAdmission {
                local_runner_key: "runner-test".to_owned(),
                managed_admission: true,
                credential_ref: Some(
                    crate::CredentialReference::new(
                        crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
                        "fixture-admission",
                    )
                    .unwrap()
                ),
                prepare_only: true,
            }]
        );
        assert!(matches!(
            parse_cli(&arguments([
                "runners",
                "configure-admission",
                "runner-test",
                "--managed-admission",
                "on",
            ])),
            Err(CliError::Usage)
        ));
        assert!(matches!(
            parse_cli(&arguments([
                "runners",
                "configure-admission",
                "runner-test",
                "--managed-admission",
                "off",
            ])),
            Ok(CliCommand::Runners {
                command: AgentCommand::RunnersConfigureAdmission {
                    managed_admission: false,
                    credential_ref: None,
                    prepare_only: false,
                    ..
                },
                json: false,
            })
        ));

        // Test runners disable with --when-idle
        let transport_disable =
            FakeTransport::with_response(AgentResponse::Runners(sample_report.clone()));
        execute_cli(
            &arguments(["runners", "disable", "runner-test", "--when-idle"]),
            &transport_disable,
            "0.1.0",
        )
        .unwrap();
        assert_eq!(
            transport_disable.requests(),
            vec![AgentCommand::RunnersDisable {
                local_runner_key: "runner-test".to_owned(),
                when_idle: true,
                prepare_only: false,
            }]
        );
    }

    #[test]
    fn controls_use_agent_commands_and_do_not_claim_runner_control() {
        let mode_transport = FakeTransport::with_response(AgentResponse::Accepted {
            snapshot: snapshot(),
        });
        execute_cli(&arguments(["mode", "work"]), &mode_transport, "0.0.0").unwrap();
        assert_eq!(
            mode_transport.requests(),
            vec![AgentCommand::SetMode {
                mode: UserMode::Work
            }]
        );

        let runner_transport = FakeTransport::with_response(AgentResponse::Snapshot(snapshot()));
        let output =
            execute_cli(&arguments(["runner", "status"]), &runner_transport, "0.0.0").unwrap();
        assert!(output.contains("Runner: UNKNOWN"));
        assert_eq!(
            runner_transport.requests(),
            vec![AgentCommand::GetRunnerStatus]
        );

        let version_transport = FakeTransport::with_response(AgentResponse::Snapshot(snapshot()));
        assert_eq!(
            execute_cli(&arguments(["version"]), &version_transport, "0.1.0-dev").unwrap(),
            "runnermesh 0.1.0-dev"
        );
        assert!(version_transport.requests().is_empty());
    }

    #[derive(Clone)]
    struct FakeTransport {
        response: AgentResponse,
        requests: std::cell::RefCell<Vec<AgentCommand>>,
    }

    impl FakeTransport {
        fn with_response(response: AgentResponse) -> Self {
            Self {
                response,
                requests: std::cell::RefCell::new(Vec::new()),
            }
        }

        fn requests(&self) -> Vec<AgentCommand> {
            self.requests.borrow().clone()
        }
    }

    impl AgentTransport for FakeTransport {
        fn call(&self, request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
            self.requests.borrow_mut().push(request.command);
            Ok(IpcResponse {
                protocol_version: IPC_PROTOCOL_VERSION,
                request_id: request.request_id,
                body: IpcResponseBody::Success(Box::new(self.response.clone())),
            })
        }
    }

    fn arguments(values: impl IntoIterator<Item = &'static str>) -> Vec<String> {
        values.into_iter().map(str::to_owned).collect()
    }

    fn snapshot() -> AgentSnapshot {
        AgentSnapshot {
            schema_version: 1,
            build: BuildProvenance {
                version: "0.1.0-dev".to_owned(),
                commit: "0123456789abcdef".to_owned(),
                channel: "dev".to_owned(),
                target: "synthetic".to_owned(),
            },
            health: AgentHealth::Healthy,
            health_reason_code: Some(ReasonCode::new("host-observed").unwrap()),
            zen: ZenOverride::Disabled,
            user_mode: UserMode::Auto,
            desired_node_state: NodeState::Drained,
            achieved_node_state: None,
            admission: AdmissionDecision {
                allow_new_work: false,
                desired_node_state: NodeState::Drained,
                reason_code: ReasonCode::new("awaiting-auto-policy").unwrap(),
                drain_requested: true,
            },
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Drained,
            ),
            runner_phase: RunnerPhase::Unknown,
            links: vec![LinkSnapshot {
                kind: LinkKind::GithubActions,
                state: LinkState::Unknown,
                reason_code: Some(ReasonCode::new("not-observed").unwrap()),
            }],
            probes: vec![ProbeSnapshot {
                id: ProbeId::new("steam-game").unwrap(),
                enabled: true,
                health: crate::ProbeHealth::Healthy,
                runtime_state: ProbeRuntimeState::Unknown,
                reason_code: Some(ReasonCode::new("not-observed").unwrap()),
            }],
            ui_preferences: UiPreferences::default(),
            effective_ui_preferences: UiPreferences::default()
                .resolve(crate::SystemPreferences::default()),
            start_on_login_preference: false,
            auto_idle_threshold_seconds: 300,
            update_checks_enabled: true,
            resource_policy: crate::ResourcePolicyConfig::default(),
            resource_capabilities: crate::ResourceControlCapabilities::default(),
            active_resource_profile: crate::ResourcePolicyProfileKey::Work,
            active_resource_reason_code: None,
            runner_resource_controls: Vec::new(),
            auto_policy: crate::AutoPolicyConfig::default(),
            auto_policy_status: crate::AutoPolicyStatus::default(),
            policy_history: Vec::new(),
            admission_sync_statuses: Vec::new(),
            mesh_config: crate::MeshConnectorConfig::default(),
            mesh_status: crate::MeshConnectorStatus::default(),
            policy_revision: 1,
            host_metrics: None,
            host_environment: None,
            parent_node_id: None,
            wsl_bridge_status: None,
            supply_budget: crate::SupplyBudgetConfig::default(),
            supply_budget_status: crate::SupplyBudgetStatus::default(),
        }
    }

    #[test]
    fn doctor_and_runners_text_omit_private_path_and_secret_shapes() {
        use crate::{
            DiscoveredCandidateView, EnrollmentState, RunnerCommandReport,
            RunnerPresentationStatus, RunnerRecordView,
        };

        let doctor = DoctorReport {
            checks: vec![DoctorCheck {
                id: ReasonCode::new("agent-health").unwrap(),
                status: DoctorStatus::Pass,
                reason_code: Some(ReasonCode::new("host-observed").unwrap()),
                remediation_hint: None,
            }],
        };
        let doctor_text = render_doctor_text(&doctor);
        assert!(doctor_text.contains("agent-health"));
        assert!(!doctor_text.contains(r"C:\"));
        assert!(!doctor_text.contains("/Users/"));
        assert!(!doctor_text.contains("ghp_"));

        let report = RunnerCommandReport {
            schema_version: 1,
            read_only: true,
            prepare_only: false,
            applied: false,
            reason_code: Some(ReasonCode::new("runners-partial-failure").unwrap()),
            records: vec![RunnerRecordView {
                local_runner_key: "runner-a".to_owned(),
                runner_id: 7,
                expected_runner_name: "fixture".to_owned(),
                desired_enabled: true,
                enrollment_state: EnrollmentState::Enrolled,
                managed_admission: false,
                backend_kind: "user-session".to_owned(),
                presentation_status: RunnerPresentationStatus::Enabled,
                memory_samples: Vec::new(),
                resource_samples: Vec::new(),
                item_applied: Some(false),
                item_reason_code: Some(ReasonCode::new("runners-item-failed").unwrap()),
                observation: None,
                credential_ref_key: None,
            }],
            discovered_keys: vec!["opaque-discovery-key".to_owned()],
            same_scope_collisions: 0,
            resource_aggregate: None,
            partial_failure: true,
            discovered_candidates: vec![DiscoveredCandidateView {
                local_discovery_key: "opaque-discovery-key".to_owned(),
                backend_kind: "user-session".to_owned(),
                disposition: "OBSERVED_ONLY".to_owned(),
                refusal_reason: None,
                enrollment_eligible: true,
                same_scope_collision: false,
            }],
        };
        let runners_text = render_runners_text(&report);
        assert!(runners_text.contains("partial_failure=true"));
        assert!(runners_text.contains("opaque-discovery-key"));
        assert!(!runners_text.contains(r"C:\fixture"));
        assert!(!runners_text.contains("actions.runner."));
        assert!(!runners_text.contains("ghp_"));
    }

    #[test]
    fn diagnostic_mode_parsing_and_privacy_boundary() {
        assert_eq!(
            parse_cli(&arguments(["status", "--diagnostic"])).unwrap(),
            CliCommand::Status {
                json: false,
                diagnostic: true,
            }
        );
        assert_eq!(
            parse_cli(&arguments(["status", "--json", "--diagnostic"])).unwrap(),
            CliCommand::Status {
                json: true,
                diagnostic: true,
            }
        );
        assert_eq!(
            parse_cli(&arguments(["status", "--diagnostic", "--json"])).unwrap(),
            CliCommand::Status {
                json: true,
                diagnostic: true,
            }
        );
        assert_eq!(
            parse_cli(&arguments(["doctor", "--diagnostic"])).unwrap(),
            CliCommand::Doctor {
                json: false,
                diagnostic: true,
            }
        );
        assert_eq!(
            parse_cli(&arguments(["doctor", "--json", "--diagnostic"])).unwrap(),
            CliCommand::Doctor {
                json: true,
                diagnostic: true,
            }
        );
        assert_eq!(
            parse_cli(&arguments(["doctor", "--diagnostic", "--json"])).unwrap(),
            CliCommand::Doctor {
                json: true,
                diagnostic: true,
            }
        );

        let snap = snapshot();
        let diag_text = render_snapshot_diagnostic_text(&snap);
        assert!(diag_text.contains("Diagnostic:"));
        assert!(diag_text.contains("schema_version="));
        assert!(!diag_text.contains(r"C:\"));
        assert!(!diag_text.contains("/Users/"));
        assert!(!diag_text.contains("ghp_"));

        let doctor = DoctorReport {
            checks: vec![DoctorCheck {
                id: ReasonCode::new("agent-health").unwrap(),
                status: DoctorStatus::Pass,
                reason_code: Some(ReasonCode::new("host-observed").unwrap()),
                remediation_hint: None,
            }],
        };
        let diag_doc = render_doctor_diagnostic_text(&doctor);
        assert!(diag_doc.contains("Diagnostic mode"));
        assert!(diag_doc.contains("agent-health"));
        assert!(!diag_doc.contains(r"C:\"));
        assert!(!diag_doc.contains("/Users/"));
        assert!(!diag_doc.contains("ghp_"));

        let transport = FakeTransport::with_response(AgentResponse::Snapshot(snap));
        let out = execute_cli(&arguments(["status", "--diagnostic"]), &transport, "0.1.0").unwrap();
        assert!(out.contains("Diagnostic:"));
    }

    #[test]
    fn v04b_mesh_remote_control_cli_parsing_and_secret_flag_rejection() {
        assert_eq!(
            parse_cli(&arguments(["mesh", "remote-control", "enable"])).unwrap(),
            CliCommand::Mesh {
                subcommand: super::MeshCliSubcommand::RemoteControl { enabled: true },
                hub_url: None,
                credential_key: None,
                allow_insecure_loopback: false,
                json: false,
            }
        );
        assert_eq!(
            parse_cli(&arguments([
                "mesh",
                "command",
                "node-1234abcd5678ef90",
                "set-mode",
                "work",
                "--ttl",
                "90",
                "--expected-revision",
                "7",
                "--idempotency-key",
                "idem-1",
            ]))
            .unwrap(),
            CliCommand::Mesh {
                subcommand: super::MeshCliSubcommand::SendCommand {
                    node_id: "node-1234abcd5678ef90".to_owned(),
                    kind: runnermesh_protocol::MeshRemoteCommandKind::SetMode {
                        mode: "work".to_owned(),
                    },
                    ttl_secs: 90,
                    expected_policy_revision: Some(7),
                    idempotency_key: Some("idem-1".to_owned()),
                },
                hub_url: None,
                credential_key: None,
                allow_insecure_loopback: false,
                json: false,
            }
        );
        assert_eq!(
            parse_cli(&arguments([
                "mesh",
                "commands",
                "node-1234abcd5678ef90",
                "--limit",
                "25"
            ]))
            .unwrap(),
            CliCommand::Mesh {
                subcommand: super::MeshCliSubcommand::ListCommands {
                    node_id: "node-1234abcd5678ef90".to_owned(),
                    limit: 25,
                },
                hub_url: None,
                credential_key: None,
                allow_insecure_loopback: false,
                json: false,
            }
        );
        // Secret hygiene: plaintext --manager-token and rmm_ in --credential-key must be rejected!
        assert!(parse_cli(&arguments([
            "mesh",
            "manager-setup",
            "--hub-url",
            "https://hub.example.test",
            "--manager-token",
            "rmm_0123456789abcdef0123456789abcdef0123456789abcdef",
        ]))
        .is_err());
        assert!(parse_cli(&arguments([
            "mesh",
            "manager-setup",
            "--hub-url",
            "https://hub.example.test",
            "--credential-key",
            "rmm_0123456789abcdef0123456789abcdef0123456789abcdef",
        ]))
        .is_err());
    }

    #[test]
    fn parser_supports_v05_mesh_coordination_commands() {
        assert_eq!(
            parse_cli(&arguments(["mesh", "coordination", "enable"])).unwrap(),
            CliCommand::Mesh {
                subcommand: super::MeshCliSubcommand::CoordinationToggle { enabled: true },
                hub_url: None,
                credential_key: None,
                allow_insecure_loopback: false,
                json: false,
            }
        );
        assert_eq!(
            parse_cli(&arguments(["mesh", "coordination", "disable"])).unwrap(),
            CliCommand::Mesh {
                subcommand: super::MeshCliSubcommand::CoordinationToggle { enabled: false },
                hub_url: None,
                credential_key: None,
                allow_insecure_loopback: false,
                json: false,
            }
        );
        assert_eq!(
            parse_cli(&arguments([
                "mesh",
                "coordination",
                "status",
                "--limit",
                "15"
            ]))
            .unwrap(),
            CliCommand::Mesh {
                subcommand: super::MeshCliSubcommand::CoordinationStatus { limit: 15 },
                hub_url: None,
                credential_key: None,
                allow_insecure_loopback: false,
                json: false,
            }
        );
        assert_eq!(
            parse_cli(&arguments(["mesh", "coordination", "dry-run"])).unwrap(),
            CliCommand::Mesh {
                subcommand: super::MeshCliSubcommand::CoordinationEvaluate { dry_run: true },
                hub_url: None,
                credential_key: None,
                allow_insecure_loopback: false,
                json: false,
            }
        );
        assert_eq!(
            parse_cli(&arguments([
                "mesh",
                "coordination",
                "set-policy",
                "--enabled",
                "true",
                "--target",
                "2",
                "--cooldown",
                "120",
                "--lease-ttl",
                "300",
                "--max-per-hour",
                "8",
                "--max-cpu",
                "80",
            ]))
            .unwrap(),
            CliCommand::Mesh {
                subcommand: super::MeshCliSubcommand::CoordinationSetPolicy {
                    policy: runnermesh_protocol::CoordinationPolicy {
                        enabled: true,
                        target_warm_admitted_runners: 2,
                        min_switch_cooldown_secs: 120,
                        lease_ttl_secs: 300,
                        max_commands_per_hour: 8,
                        max_host_cpu_percent: 80,
                        ..runnermesh_protocol::CoordinationPolicy::default()
                    },
                },
                hub_url: None,
                credential_key: None,
                allow_insecure_loopback: false,
                json: false,
            }
        );
    }
}
