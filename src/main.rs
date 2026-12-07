mod api;
mod cli;
mod config;
mod daemon;
mod logging;
mod tui;

use anyhow::Result;
use clap::Parser;
use cli::Cli;
use tracing::error;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();

    if args.len() >= 3 && args[1] == "--daemon-mode" {
        let port: u16 = args[2].parse().unwrap_or(config::DEFAULT_PORT);
        let _log_guard = logging::init_logging().ok();
        let mut daemon = match daemon::Daemon::new(port).await {
            Ok(d) => d,
            Err(e) => {
                error!("Daemon initialization failed: {}", e);
                drop(_log_guard);
                return Err(e);
            }
        };
        if let Err(e) = daemon.run().await {
            error!("Daemon terminated with error: {}", e);
            drop(_log_guard);
            return Err(e);
        }
        return Ok(());
    }

    let config = config::load_config();
    let _log_guard = logging::init_logging().ok();

    let cli = Cli::parse();

    match cli.command {
        None => {
            if let Err(e) = tui::run_tui(config.port).await {
                error!("TUI failed: {}", e);
                eprintln!("Error: {}", e);
                drop(_log_guard);
                std::process::exit(1);
            }
        }
        Some(cmd) => {
            let json_mode = cli.json;
            if let Err(e) = cli::handle_cli_command(cmd, config.port, json_mode).await {
                error!("CLI command failed: {}", e);
                if json_mode {
                    println!("{}", serde_json::json!({ "error": e.to_string() }));
                } else {
                    eprintln!("Error: {}", e);
                }
                drop(_log_guard);
                std::process::exit(1);
            }
        }
    }

    Ok(())
}
