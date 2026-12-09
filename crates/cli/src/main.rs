mod commands;
mod hook;
mod installer;
mod tutorial;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use etiage_serveur::{Config, Daemon, Probes};
use etiage_sondes::{MacNotifier, MacProcesses, StatfsDisk, SystemClock};

#[derive(Parser)]
#[command(
    name = "etiage",
    version,
    about = "Watch disk space on a macOS machine and alert"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon (launchd keeps it alive).
    Daemon,
    /// Current state. Exit codes: 0 ok, 1 attention, 2 alerte, 3 critique,
    /// 4 daemon unreachable.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Read-only inventory of what is recoverable.
    Inventory {
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Sample history.
    History {
        #[arg(long)]
        since: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Silence reminders for the current level (ex. --for 4h).
    Acknowledge {
        #[arg(long = "for")]
        duration: String,
    },
    /// Output for an agent-harness hook (never blocks, always exits 0).
    Hook {
        /// Target harness: `claude-code`.
        harness: String,
    },
    /// Install the binary and the LaunchAgent, register the local MCP server
    /// with the harness CLIs on PATH, and print the Claude Code hook to paste.
    Installer {
        /// Print what would be done without touching anything.
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
    /// Print a short tutorial: why etiage exists and how to use it.
    Tutorial,
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let data_dir = commands::data_dir();
    let config = match Config::load(&data_dir) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("etiage: unreadable configuration: {error}");
            return ExitCode::from(2);
        }
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    match cli.command {
        Command::Daemon => daemon(config, data_dir).await,
        Command::Status { json } => commands::status(config.port_cli, json).await,
        Command::Inventory { force, json } => {
            commands::inventory(config.port_cli, force, json, now).await
        }
        Command::History { since, json } => {
            commands::history(config.port_cli, since.as_deref(), json, now).await
        }
        Command::Acknowledge { duration } => {
            commands::acknowledge(config.port_cli, &duration, now).await
        }
        Command::Hook { harness } => {
            if harness == "claude-code" {
                let text = hook::run_claude_code_hook(config.port_cli, &data_dir, now).await;
                if !text.is_empty() {
                    println!("{text}");
                }
                ExitCode::from(0) // a hook must not fail the agent's session
            } else {
                eprintln!("etiage: unknown harness \"{harness}\" (expected: claude-code)");
                ExitCode::from(2)
            }
        }
        Command::Tutorial => {
            print!("{}", tutorial::tutorial_text());
            ExitCode::from(0)
        }
        Command::Installer { dry_run } => {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/"));
            let binary = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("etiage"));
            let uid = unsafe { libc::getuid() };
            // Only this arm builds a real installer. Tests inject a runner
            // that executes nothing: `Installer::new()` here would write the
            // harness configuration of the machine running the suite.
            let runner = mcp_install::Installer::new().scope(mcp_install::Scope::User);
            match installer::installer(dry_run, !dry_run, &home, &binary, &data_dir, uid, &runner) {
                Ok(text) => {
                    println!("{text}");
                    ExitCode::from(0)
                }
                Err(error) => {
                    eprintln!("etiage: install failed: {error}");
                    ExitCode::from(1)
                }
            }
        }
    }
}

/// Runs the daemon with the real probes. A second daemon is refused the
/// command port: the message goes to stderr and the exit code is 1.
async fn daemon(config: Config, data_dir: std::path::PathBuf) -> ExitCode {
    if let Err(error) = std::fs::create_dir_all(&data_dir) {
        eprintln!("etiage: data directory unreadable: {error}");
        return ExitCode::from(2);
    }
    let probes = Probes {
        disk: Arc::new(StatfsDisk::new(config.volume.clone())),
        processes: Arc::new(MacProcesses),
        clock: Arc::new(SystemClock),
        notifier: Arc::new(MacNotifier),
    };
    let daemon = Arc::new(Daemon::new(config, probes, data_dir));
    match daemon.serve().await {
        Ok(()) => ExitCode::from(0),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_cli_validates_and_exposes_the_english_commands() {
        let cmd = Cli::command();
        let names: Vec<&str> = cmd
            .get_subcommands()
            .map(|subcommand| subcommand.get_name())
            .collect();
        Cli::command().debug_assert();
        for expected in [
            "daemon",
            "status",
            "inventory",
            "history",
            "acknowledge",
            "hook",
            "installer",
            "tutorial",
        ] {
            assert!(
                names.contains(&expected),
                "{expected} missing from {names:?}"
            );
        }
    }
}
