//! The `plumb` command. Every subcommand is a client of the daemon's
//! protocol; this binary also contains the daemon itself.

use std::{net::SocketAddr, process::ExitCode, sync::Arc};

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "plumb", version, about = "Build and test web and mobile apps")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve canned, schema-valid protocol replies for building clients.
    MockServer {
        /// Address to listen on. Port 0 picks a free port.
        #[arg(long, default_value = "127.0.0.1:7777")]
        listen: SocketAddr,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    match Cli::parse().command {
        Command::MockServer { listen } => {
            let listener = match tokio::net::TcpListener::bind(listen).await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("plumb: cannot listen on {listen}: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let addr = listener
                .local_addr()
                .expect("bound listener has an address");
            println!("plumb mock server listening on ws://{addr}");
            if let Err(e) = plumb_daemon::serve(listener, Arc::new(plumb_daemon::mock::Mock)).await
            {
                eprintln!("plumb: mock server stopped: {e}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
    }
}
