use std::process::ExitCode;

use clap::Parser;
use lexigame_ctl::cli::Cli;
use lexigame_ctl::execute_cli;
use tracing_subscriber::EnvFilter;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    let json = cli.global.json;
    let command = cli.command.as_ctl_command();

    match execute_cli(&cli).await {
        Ok(output) => {
            println!("{}", output.format_stdout(json));
            ExitCode::SUCCESS
        }
        Err(err) => {
            if json {
                eprintln!("{}", err.to_json_diagnostic(command));
            } else {
                eprintln!("error: {err}");
                eprintln!("hint: {}", err.hint());
            }
            ExitCode::from(err.exit_code() as u8)
        }
    }
}
