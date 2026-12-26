use std::{env, process, time::Duration};

use runnermesh::{execute_cli, LocalAgentTransport};

fn main() {
    let raw_args = env::args().skip(1).collect::<Vec<_>>();
    #[cfg(unix)]
    let (transport, arguments) = if raw_args.len() >= 2 && raw_args[0] == "--socket" {
        let ep = runnermesh::IpcEndpoint::for_unix_socket_path(raw_args[1].clone().into());
        (
            LocalAgentTransport::with_endpoint(Duration::from_secs(5), ep),
            raw_args[2..].to_vec(),
        )
    } else {
        (LocalAgentTransport::new(Duration::from_secs(5)), raw_args)
    };
    #[cfg(not(unix))]
    let (transport, arguments) = (LocalAgentTransport::new(Duration::from_secs(5)), raw_args);

    match execute_cli(&arguments, &transport, env!("CARGO_PKG_VERSION")) {
        Ok(output) => println!("{output}"),
        Err(runnermesh::CliError::WorkflowAuditFailed(report)) => {
            println!("{report}");
            process::exit(2);
        }
        Err(error) => {
            eprintln!("runnermesh: {error}");
            process::exit(2);
        }
    }
}
