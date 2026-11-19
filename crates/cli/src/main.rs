mod commandes;
mod hook;
mod installer;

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
    about = "Surveille l'espace disque d'un poste macOS et alerte"
)]
struct Cli {
    #[command(subcommand)]
    commande: SousCommande,
}

#[derive(Subcommand)]
enum SousCommande {
    /// Lance le démon (launchd le garde en vie).
    Daemon,
    /// État courant. Codes de sortie : 0 ok, 1 attention, 2 alerte, 3 critique,
    /// 4 démon injoignable.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Inventaire en lecture seule de ce qui est récupérable.
    Inventaire {
        #[arg(long)]
        forcer: bool,
        #[arg(long)]
        json: bool,
    },
    /// Historique des échantillons.
    Historique {
        #[arg(long)]
        depuis: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Fait taire les rappels du niveau courant (ex. --pendant 4h).
    Acquitter {
        #[arg(long)]
        pendant: String,
    },
    /// Sortie pour un hook de harnais d'agent (ne bloque jamais, sort 0).
    Hook {
        /// Harnais cible : `claude-code`.
        harnais: String,
    },
    /// Pose le binaire dans ~/.local/bin et le LaunchAgent, puis affiche les
    /// blocs de configuration à ajouter à la main.
    Installer {
        /// Affiche ce qui serait fait sans rien toucher.
        #[arg(long)]
        a_blanc: bool,
    },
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
            eprintln!("etiage : configuration illisible : {e}");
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
                eprintln!("etiage : harnais inconnu « {harnais} » (attendu : claude-code)");
                ExitCode::from(2)
            }
        }
        SousCommande::Installer { a_blanc } => {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/"));
            let binaire = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("etiage"));
            let uid = unsafe { libc::getuid() };
            match installer::installer(a_blanc, !a_blanc, &home, &binaire, &dossier, uid) {
                Ok(texte) => {
                    println!("{texte}");
                    ExitCode::from(0)
                }
                Err(e) => {
                    eprintln!("etiage : installation échouée : {e}");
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
        eprintln!("etiage : dossier de données illisible : {e}");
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
