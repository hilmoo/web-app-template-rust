mod healthcheck;
mod migrate;
mod serve;

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use tracing_subscriber::fmt::writer::BoxMakeWriter;

use crate::config::Config;
use crate::helper::logging;

#[derive(Debug, Parser)]
#[command(name = "web-app-template", about = "Web app template server")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the application server
    Serve,
    /// Database migration commands
    Migrate {
        #[command(subcommand)]
        action: migrate::Action,
    },
    /// Perform a healthcheck by hitting the /api/health endpoint
    Healthcheck,
}

pub async fn run() -> ExitCode {
    let cfg = match Config::from_env() {
        Ok(cfg) => cfg,
        Err(err) => {
            log_bootstrap_error("failed to load config", &err);
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = logging::init(&cfg.log_level, &cfg.log_output) {
        log_bootstrap_error("failed to initialize logger", &err);
        return ExitCode::FAILURE;
    }

    let cli = Cli::parse();
    let result = match cli.command {
        Command::Serve => serve::run(cfg).await,
        Command::Migrate { action } => migrate::run(&cfg, action).await,
        Command::Healthcheck => healthcheck::run(&cfg).await,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(error = format!("{err:#}"), "command failed");
            ExitCode::FAILURE
        }
    }
}

fn log_bootstrap_error(msg: &str, err: &dyn std::fmt::Display) {
    let subscriber = tracing_subscriber::fmt()
        .with_writer(BoxMakeWriter::new(std::io::stdout))
        .finish();
    tracing::subscriber::with_default(subscriber, || tracing::error!(error = %err, "{msg}"));
}
