mod commandes;
mod hook;
mod installer;
mod tutoriel;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use etiage_serveur::{Config, Demon, Sondes};
use etiage_sondes::{DisqueStatfs, HorlogeSysteme, NotifieurMac, ProcessusMac};

#[derive(Parser)]
#[command(
    name = "etiage",
    version,
    about = "Watch disk space on a macOS machine and alert"
)]
struct Cli {
    #[command(subcommand)]
    commande: SousCommande,
}

#[derive(Subcommand)]
enum SousCommande {
    /// Run the daemon (launchd keeps it alive).
    Daemon,
    /// Current state. Exit codes: 0 ok, 1 attention, 2 alerte, 3 critique,
    /// 4 daemon unreachable.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Read-only inventory of what is recoverable.
    #[command(name = "inventory")]
    Inventaire {
        #[arg(long = "force")]
        forcer: bool,
        #[arg(long)]
        json: bool,
    },
    /// Sample history.
    #[command(name = "history")]
    Historique {
        #[arg(long = "since")]
        depuis: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Silence reminders for the current level (ex. --for 4h).
    #[command(name = "acknowledge")]
    Acquitter {
        #[arg(long = "for")]
        pendant: String,
    },
    /// Output for an agent-harness hook (never blocks, always exits 0).
    Hook {
        /// Target harness: `claude-code`.
        harnais: String,
    },
    /// Install the binary and the LaunchAgent, register the local MCP server
    /// with the harness CLIs on PATH, and print the Claude Code hook to paste.
    Installer {
        /// Print what would be done without touching anything.
        #[arg(long = "dry-run")]
        a_blanc: bool,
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
    let dossier = commandes::dossier_donnees();
    let config = match Config::charger(&dossier) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("etiage: unreadable configuration: {e}");
            return ExitCode::from(2);
        }
    };
    let maintenant = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    match cli.commande {
        SousCommande::Daemon => daemon(config, dossier).await,
        SousCommande::Status { json } => commandes::status(config.port_cli, json).await,
        SousCommande::Inventaire { forcer, json } => {
            commandes::inventaire(config.port_cli, forcer, json, maintenant).await
        }
        SousCommande::Historique { depuis, json } => {
            commandes::historique(config.port_cli, depuis.as_deref(), json, maintenant).await
        }
        SousCommande::Acquitter { pendant } => {
            commandes::acquitter(config.port_cli, &pendant, maintenant).await
        }
        SousCommande::Hook { harnais } => {
            if harnais == "claude-code" {
                let texte =
                    hook::lancer_hook_claude_code(config.port_cli, &dossier, maintenant).await;
                if !texte.is_empty() {
                    println!("{texte}");
                }
                ExitCode::from(0) // un hook ne fait jamais échouer une session
            } else {
                eprintln!("etiage: unknown harness \"{harnais}\" (expected: claude-code)");
                ExitCode::from(2)
            }
        }
        SousCommande::Tutorial => {
            print!("{}", tutoriel::texte_tutoriel());
            ExitCode::from(0)
        }
        SousCommande::Installer { a_blanc } => {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/"));
            let binaire = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("etiage"));
            let uid = unsafe { libc::getuid() };
            // Seul ce chemin lance les vraies CLI. Les tests injectent un
            // coureur qui n'exécute rien : un ProcessRunner ici écrirait la
            // configuration du poste qui fait tourner la suite.
            let poseur = mcp_install::Installer::new().scope(mcp_install::Scope::User);
            match installer::installer(a_blanc, !a_blanc, &home, &binaire, &dossier, uid, &poseur) {
                Ok(texte) => {
                    println!("{texte}");
                    ExitCode::from(0)
                }
                Err(e) => {
                    eprintln!("etiage: install failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
    }
}

/// Lance le démon avec les sondes réelles. Un second démon se voit refuser
/// le port de commande : message sur stderr, code 1.
async fn daemon(config: Config, dossier: std::path::PathBuf) -> ExitCode {
    if let Err(e) = std::fs::create_dir_all(&dossier) {
        eprintln!("etiage: data directory unreadable: {e}");
        return ExitCode::from(2);
    }
    let sondes = Sondes {
        disque: Arc::new(DisqueStatfs::new(config.volume.clone())),
        processus: Arc::new(ProcessusMac),
        horloge: Arc::new(HorlogeSysteme),
        notifieur: Arc::new(NotifieurMac),
    };
    let demon = Arc::new(Demon::new(config, sondes, dossier));
    match demon.servir().await {
        Ok(()) => ExitCode::from(0),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn la_cli_se_valide_et_expose_les_commandes_anglaises() {
        let cmd = Cli::command();
        let noms: Vec<&str> = cmd.get_subcommands().map(|s| s.get_name()).collect();
        Cli::command().debug_assert();
        for attendu in [
            "daemon",
            "status",
            "inventory",
            "history",
            "acknowledge",
            "hook",
            "installer",
            "tutorial",
        ] {
            assert!(noms.contains(&attendu), "{attendu} absent de {noms:?}");
        }
    }
}
