pub mod cli;
pub mod error;
pub mod transport;

use std::time::Duration;

use lexigame_types::{CtlAck, CtlCommand};
use serde::Serialize;

use crate::cli::{command_label, Cli, Commands};
use crate::error::CtlError;
use crate::transport::{resolve_endpoint, send_command};

/// Successful execution output produced by `lexigame-ctl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOutput {
    Endpoint { endpoint: String },
    Ack { command: CtlCommand, ack: CtlAck },
}

#[derive(Serialize)]
struct EndpointJson<'a> {
    ok: bool,
    endpoint: &'a str,
}

impl CommandOutput {
    /// Formats stdout text according to `--json`.
    pub fn format_stdout(&self, json: bool) -> String {
        match self {
            Self::Endpoint { endpoint } => {
                if json {
                    serde_json::to_string(&EndpointJson { ok: true, endpoint })
                        .expect("endpoint JSON serialization cannot fail")
                } else {
                    endpoint.clone()
                }
            }
            Self::Ack { command, ack } => {
                if json {
                    serde_json::to_string(ack).expect("CtlAck JSON serialization cannot fail")
                } else {
                    match (*command, ack.status.as_deref()) {
                        (CtlCommand::Ping, Some(status)) => status.to_string(),
                        (CtlCommand::Ping, None) => "pong".to_string(),
                        (CtlCommand::Status, Some(status)) => status.to_string(),
                        (_, Some(status)) => format!("ok: {} ({status})", command_label(*command)),
                        (_, None) => format!("ok: {}", command_label(*command)),
                    }
                }
            }
        }
    }
}

/// Executes a parsed [`Cli`] command against the configured IPC endpoint.
pub async fn execute_cli(cli: &Cli) -> Result<CommandOutput, CtlError> {
    let endpoint = resolve_endpoint(cli.global.socket.as_deref())?;
    match &cli.command {
        Commands::Endpoint => Ok(CommandOutput::Endpoint {
            endpoint: endpoint.to_string_lossy().into_owned(),
        }),
        _ => {
            let command = cli
                .command
                .as_ctl_command()
                .expect("every non-endpoint subcommand maps to CtlCommand");
            let timeout = Duration::from_millis(cli.global.timeout_ms);
            let ack = send_command(&endpoint, command, timeout).await?;
            Ok(CommandOutput::Ack { command, ack })
        }
    }
}
