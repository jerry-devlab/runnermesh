//! Windows acceptance of the production discovery scheduler and inventory
//! cache using the real local observation sources and an isolated IPC scope.
#[cfg(not(windows))]
fn main() {
    eprintln!("The inventory acceptance fixture requires Windows");
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use runnermesh::{
        agent_runtime::start_inventory_observation_sandbox, AgentCommand, IpcClient, IpcEndpoint,
        IpcRequest, IpcResponseBody,
    };
    use std::{path::PathBuf, time::Duration};

    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [scope, root] = args.as_slice() else {
        return Err(
            "usage: desktop_inventory_observation <32 hex characters> <new absolute root>".into(),
        );
    };
    let root = PathBuf::from(root);
    if scope.len() != 32
        || !scope.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !root.is_absolute()
    {
        return Err("invalid isolated scope or fixture root".into());
    }
    std::fs::create_dir(&root)?;
    let endpoint = IpcEndpoint::for_test_scope(format!("rm-ui-fixture-{scope}"));
    let mut runtime = start_inventory_observation_sandbox(
        root.clone(),
        endpoint.clone(),
        Duration::from_secs(20),
    )?;
    let query = IpcClient::new(endpoint, Duration::from_secs(10));
    let initial = query.call(IpcRequest::new(AgentCommand::RunnersDiscover))?;
    if !matches!(initial.body, IpcResponseBody::Success(_)) {
        return Err("isolated inventory did not accept the baseline observation".into());
    }
    std::fs::write(root.join("ready"), "ready")?;
    while !runtime.is_exit_requested() && !root.join("shutdown").exists() {
        std::thread::sleep(Duration::from_millis(100));
    }
    runtime.shutdown_with_timeout(Duration::from_secs(6))?;
    Ok(())
}
