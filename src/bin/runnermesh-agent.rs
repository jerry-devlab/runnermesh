#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    let mut arguments = std::env::args_os().skip(1);
    let mut development_root = None;
    let mut installed_root = None;
    let mut runner_home = None;
    let mut process_probe_names = Vec::new();

    while let Some(argument) = arguments.next() {
        match argument.to_string_lossy().as_ref() {
            "--development-root" => development_root = arguments.next().map(Into::into),
            "--installed-root" => installed_root = arguments.next().map(Into::into),
            "--runner-home" => runner_home = arguments.next().map(Into::into),
            "--process-probe-executable" => {
                let Some(name) = arguments.next() else {
                    exit_with_error("process probe executable value is missing");
                };
                process_probe_names.push(name.to_string_lossy().into_owned());
            }
            _ => exit_with_error("unsupported argument"),
        }
    }

    if development_root.is_none()
        && installed_root.is_none()
        && runner_home.is_none()
        && process_probe_names.is_empty()
    {
        installed_root = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().and_then(|bin| bin.parent()).map(Into::into));
    }

    let result = match (development_root, installed_root) {
        (Some(development_root), None) => runnermesh::agent_runtime::run_development_agent(
            development_root,
            runner_home,
            process_probe_names,
        ),
        (None, Some(installed_root)) if runner_home.is_none() && process_probe_names.is_empty() => {
            runnermesh::agent_runtime::run_installed_agent(installed_root)
        }
        _ => Err(runnermesh::AgentRunError::Startup(
            "exactly one Agent runtime profile is required".to_owned(),
        )),
    };
    let exit = runnermesh::agent_runtime::handle_agent_entrypoint_result(
        result,
        std::time::Duration::from_secs(5),
    );
    if exit.exit_code() != 0 {
        std::process::exit(exit.exit_code());
    }
}

#[cfg(windows)]
fn exit_with_error(error: &str) -> ! {
    eprintln!("runnermesh-agent: {error}");
    std::process::exit(2)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn main() {
    let mut args = std::env::args_os().skip(1);
    let mut launch = match runnermesh::linux_agent_runtime::LinuxAgentLaunchConfig::default_paths()
    {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("runnermesh-agent: {err}");
            std::process::exit(2);
        }
    };

    while let Some(arg) = args.next() {
        match arg.to_string_lossy().as_ref() {
            "--version" | "version" => {
                let prov = runnermesh::linux_agent_runtime::linux_build_provenance();
                println!(
                    "{}",
                    serde_json::to_string(&prov).expect("build provenance must serialize")
                );
                return;
            }
            "--config" => {
                let Some(val) = args.next() else {
                    eprintln!("runnermesh-agent: --config requires a path");
                    std::process::exit(2);
                };
                launch.config_path = val.into();
            }
            "--state-dir" => {
                let Some(val) = args.next() else {
                    eprintln!("runnermesh-agent: --state-dir requires a path");
                    std::process::exit(2);
                };
                launch.state_dir = val.into();
            }
            "--socket" => {
                let Some(val) = args.next() else {
                    eprintln!("runnermesh-agent: --socket requires a path");
                    std::process::exit(2);
                };
                launch.socket_path = Some(val.into());
            }
            "--runner-home" => {
                let Some(val) = args.next() else {
                    eprintln!("runnermesh-agent: --runner-home requires a path");
                    std::process::exit(2);
                };
                launch.runner_home = Some(val.into());
            }
            "--node-profile" => {
                let Some(val) = args.next() else {
                    eprintln!("runnermesh-agent: --node-profile requires a value");
                    std::process::exit(2);
                };
                let Some(parsed) = runnermesh::NodeProfile::parse_cli(&val.to_string_lossy())
                else {
                    eprintln!("runnermesh-agent: unsupported --node-profile value");
                    std::process::exit(2);
                };
                launch.node_profile_override = Some(parsed);
            }
            other => {
                eprintln!("runnermesh-agent: unsupported argument: {other}");
                std::process::exit(2);
            }
        }
    }

    if let Err(err) = runnermesh::linux_agent_runtime::run_linux_headless_agent(launch) {
        eprintln!("runnermesh-agent: {err}");
        std::process::exit(1);
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn main() {
    eprintln!("runnermesh-agent is only available on Windows, Linux, and macOS");
    std::process::exit(2);
}
