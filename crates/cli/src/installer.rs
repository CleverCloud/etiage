//! `etiage installer [--dry-run]` : pose le binaire et le LaunchAgent, charge
//! l'agent, déclare le serveur MCP en appelant les CLI des harnais, puis
//! affiche le hook Claude Code à coller à la main.
//!
//! Les CLI passent par mcp-install. étiage n'écrit pas les fichiers de
//! configuration des harnais, que d'autres sessions partagent. Le hook
//! n'a pas de commande d'installation.

use std::path::{Path, PathBuf};
use std::process::Command;

use mcp_install::{Error, Harness, Installer, Outcome, Runner, Server};

/// Identité publique du LaunchAgent.
///
/// launchd retrouve l'agent par cette chaîne. Un nom personnel lierait
/// chaque installation à un poste plutôt qu'au projet publié.
pub const LABEL: &str = "com.clever-cloud.etiage";
/// Port du serveur MCP déclaré auprès des harnais.
pub const PORT_MCP: u16 = 47_113;

/// Harnais auxquels on déclare le serveur HTTP local.
///
/// Liste fermée, Amazon Q compris : sa CLI refuse le HTTP, et ce refus
/// doit apparaître dans le compte rendu. `Harness` est `non_exhaustive`,
/// donc un harnais ajouté plus tard à mcp-install n'est pas branché tout seul.
const HARNAIS: &[Harness] = &[
    Harness::ClaudeCode,
    Harness::Codex,
    Harness::Pi,
    Harness::Grok,
    Harness::OpenCode,
    Harness::Vibe,
    Harness::Gemini,
    Harness::Cline,
    Harness::Amp,
    Harness::AmazonQ,
];

/// Génère le plist du LaunchAgent. Le binaire pointé est toujours
/// `~/.local/bin/etiage`, jamais un répertoire `target/`.
pub fn generer_plist(domicile: &Path, dossier_donnees: &Path) -> String {
    let binaire = domicile.join(".local/bin/etiage");
    let log = dossier_donnees.join("daemon.log");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>daemon</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardOutPath</key>
  <string>{}</string>
  <key>StandardErrorPath</key>
  <string>{}</string>
</dict>
</plist>
"#,
        binaire.display(),
        log.display(),
        log.display()
    )
}

/// Copie le binaire courant vers `~/.local/bin/etiage` et écrit le plist.
/// Rend le chemin du plist.
pub fn poser_fichiers(
    domicile: &Path,
    binaire: &Path,
    dossier_donnees: &Path,
) -> Result<PathBuf, String> {
    let bin_dir = domicile.join(".local/bin");
    std::fs::create_dir_all(&bin_dir).map_err(|e| e.to_string())?;
    let bin = bin_dir.join("etiage");
    std::fs::copy(binaire, &bin).map_err(|e| format!("copie du binaire : {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    let agents = domicile.join("Library/LaunchAgents");
    std::fs::create_dir_all(&agents).map_err(|e| e.to_string())?;
    let plist = agents.join(format!("{LABEL}.plist"));
    std::fs::write(&plist, generer_plist(domicile, dossier_donnees))
        .map_err(|e| format!("écriture du plist : {e}"))?;
    Ok(plist)
}

/// Charge l'agent via launchctl (bootout préalable s'il est déjà chargé).
pub fn charger_agent(plist: &Path, uid: u32) -> Result<(), String> {
    let domaine = format!("gui/{uid}");
    let _ = Command::new("launchctl")
        .args(["bootout", &domaine, plist.to_str().unwrap_or("")])
        .status();
    let statut = Command::new("launchctl")
        .args(["bootstrap", &domaine, plist.to_str().unwrap_or("")])
        .status()
        .map_err(|e| e.to_string())?;
    if statut.success() {
        Ok(())
    } else {
        Err(format!("launchctl bootstrap a rendu {statut}"))
    }
}

/// Le hook Claude Code, à coller à la main.
///
/// mcp-install sait déclarer un serveur. Aucune CLI de harnais ne pose
/// ce hook.
pub fn bloc_hook() -> String {
    "\
Hook Claude Code, à coller dans ~/.claude/settings.json (SessionStart et UserPromptSubmit).
Aucune CLI de harnais ne pose ce hook :

   \"hooks\": {
     \"SessionStart\": [
       { \"matcher\": \"\", \"hooks\": [ { \"type\": \"command\", \"command\": \"etiage hook claude-code\" } ] }
     ],
     \"UserPromptSubmit\": [
       { \"matcher\": \"\", \"hooks\": [ { \"type\": \"command\", \"command\": \"etiage hook claude-code\" } ] }
     ]
   }
"
    .to_string()
}

fn serveur_mcp() -> Result<Server, String> {
    Server::http("etiage", format!("http://127.0.0.1:{PORT_MCP}/mcp")).map_err(|e| e.to_string())
}

fn ligne_commande(commande: &mcp_install::Invocation) -> String {
    std::iter::once(commande.program.as_str())
        .chain(commande.args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ")
}

fn texte_issue(issue: Outcome) -> &'static str {
    match issue {
        Outcome::Installed => "déclaré",
        Outcome::Replaced => "remplacé",
        Outcome::AlreadyInstalled => "déjà déclaré",
        // Une installation ne retire rien. Une variante future reste visible
        // sans qu'on lui invente un sens.
        _ => "terminé",
    }
}

/// Déclare le serveur auprès de chaque harnais de [`HARNAIS`].
///
/// `a_blanc` n'appelle pas le coureur : seules les commandes prévues sont
/// écrites. Un harnais absent ou en échec ne stoppe pas les suivants.
/// L'échec reste dans le texte. Renvoyer `Err` après la pose des fichiers
/// ferait croire que l'installation n'a rien fait, alors que le démon est
/// déjà en place.
fn declarer_mcp<R: Runner>(a_blanc: bool, poseur: &Installer<R>, serveur: &Server) -> String {
    let mut out = String::new();
    if a_blanc {
        out.push_str(&format!(
            "[à blanc] déclarerait le serveur MCP etiage (http://127.0.0.1:{PORT_MCP}/mcp) :\n"
        ));
    } else {
        out.push_str(&format!(
            "serveur MCP etiage (http://127.0.0.1:{PORT_MCP}/mcp) :\n"
        ));
    }
    for harnais in HARNAIS {
        let texte = match poseur.install_command(*harnais, serveur) {
            Err(e @ Error::Unsupported { .. }) => {
                format!("{harnais} : ne prend pas ce serveur ({e})")
            }
            Err(e) => format!("{harnais} : {e}"),
            Ok(commande) if a_blanc => ligne_commande(&commande),
            Ok(_) => match poseur.install(*harnais, serveur) {
                Ok(issue) => format!("{harnais} : {}", texte_issue(issue)),
                Err(Error::ProgramNotFound { .. }) => format!("{harnais} : absent"),
                Err(e @ Error::Unsupported { .. }) => {
                    format!("{harnais} : ne prend pas ce serveur ({e})")
                }
                Err(e) => format!("{harnais} : échec : {e}"),
            },
        };
        if a_blanc {
            out.push_str(&format!("[à blanc] {texte}\n"));
        } else {
            out.push_str(&format!("{texte}\n"));
        }
    }
    out
}

/// Installe étiage. `a_blanc` : affiche ce qui serait fait sans rien toucher.
/// `charger` : lance launchctl (désactivé dans les tests).
/// `poseur` : les CLI des harnais. Les tests passent un coureur qui enregistre
/// les commandes au lieu de les lancer.
pub fn installer<R: Runner>(
    a_blanc: bool,
    charger: bool,
    domicile: &Path,
    binaire: &Path,
    dossier_donnees: &Path,
    uid: u32,
    poseur: &Installer<R>,
) -> Result<String, String> {
    let serveur = serveur_mcp()?;
    let plist = domicile
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist"));
    let bin = domicile.join(".local/bin/etiage");
    let mut out = String::new();
    if a_blanc {
        out += &format!(
            "[à blanc] copierait {} vers {}\n[à blanc] écrirait le plist {}\n[à blanc] chargerait l'agent {LABEL} (launchctl bootstrap gui/{uid})\n",
            binaire.display(),
            bin.display(),
            plist.display(),
        );
        out += &declarer_mcp(true, poseur, &serveur);
        out += &bloc_hook();
        return Ok(out);
    }
    let plist = poser_fichiers(domicile, binaire, dossier_donnees)?;
    out += &format!(
        "binaire posé : {}\nplist écrit : {}\n",
        bin.display(),
        plist.display()
    );
    if charger {
        charger_agent(&plist, uid)?;
        out += &format!("agent {LABEL} chargé (launchctl bootstrap gui/{uid})\n");
    }
    out += &declarer_mcp(false, poseur, &serveur);
    out += &bloc_hook();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    static COMPTEUR: AtomicU32 = AtomicU32::new(0);

    fn tmp() -> PathBuf {
        let n = COMPTEUR.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("etiage-install-{}-{}", std::process::id(), n))
    }

    fn preparer() -> (PathBuf, PathBuf) {
        let d = tmp();
        let binaire = d.join("etiage-binaire");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(&binaire, "binaire").unwrap();
        (d, binaire)
    }

    fn poseur<R: Runner>(coureur: R) -> Installer<R> {
        Installer::with_runner(coureur).scope(mcp_install::Scope::User)
    }

    /// Panique si une commande part : le parcours à blanc ne doit rien lancer.
    struct Interdit;

    impl Runner for Interdit {
        fn run(
            &self,
            invocation: &mcp_install::Invocation,
        ) -> mcp_install::Result<mcp_install::Output> {
            panic!("le parcours à blanc a lancé {invocation:?}");
        }
    }

    /// Répond sans processus. Un `ProcessRunner` écrirait la configuration
    /// réelle du poste qui lance les tests.
    #[derive(Clone)]
    struct Script {
        appels: Arc<Mutex<Vec<Vec<String>>>>,
        politique: Politique,
    }

    #[derive(Clone, Copy)]
    enum Politique {
        SelonHarnais,
        GrokAbsent,
        ClaudeEnEchec,
        TousAbsents,
    }

    impl Script {
        fn nouveau(politique: Politique) -> Self {
            Self {
                appels: Arc::new(Mutex::new(Vec::new())),
                politique,
            }
        }

        fn appels(&self) -> Vec<Vec<String>> {
            self.appels.lock().expect("script").clone()
        }
    }

    impl Runner for Script {
        fn run(
            &self,
            invocation: &mcp_install::Invocation,
        ) -> mcp_install::Result<mcp_install::Output> {
            let mut ligne = vec![invocation.program.clone()];
            ligne.extend(invocation.args.iter().cloned());
            self.appels.lock().expect("script").push(ligne);
            let ajoute = mcp_install::Output {
                status: 0,
                stdout: "Added".to_owned(),
                stderr: String::new(),
            };
            match self.politique {
                Politique::TousAbsents => Err(Error::ProgramNotFound {
                    program: invocation.program.clone(),
                }),
                Politique::GrokAbsent if invocation.program == "grok" => {
                    Err(Error::ProgramNotFound {
                        program: "grok".to_owned(),
                    })
                }
                Politique::ClaudeEnEchec if invocation.program == "claude" => {
                    Ok(mcp_install::Output {
                        status: 2,
                        stdout: String::new(),
                        stderr: "nope".to_owned(),
                    })
                }
                Politique::SelonHarnais if invocation.program == "claude" => {
                    Ok(mcp_install::Output {
                        status: 1,
                        stdout: String::new(),
                        stderr: "MCP server etiage already exists in user config".to_owned(),
                    })
                }
                Politique::SelonHarnais
                    if invocation.program == "codex"
                        && invocation.args.get(1).map(String::as_str) == Some("get") =>
                {
                    Ok(mcp_install::Output {
                        status: 1,
                        stdout: String::new(),
                        stderr: "No MCP server named 'etiage' found.".to_owned(),
                    })
                }
                Politique::SelonHarnais if invocation.program == "pi" => Ok(mcp_install::Output {
                    status: 0,
                    stdout: "Replaced user MCP server \"etiage\".".to_owned(),
                    stderr: String::new(),
                }),
                _ => Ok(ajoute),
            }
        }
    }

    #[test]
    fn le_plist_pointe_vers_local_bin() {
        let d = tmp();
        let plist = generer_plist(&d, &d.join("Library/Application Support/etiage"));
        assert!(plist.contains("<string>com.clever-cloud.etiage</string>"));
        assert!(plist.contains(&format!(
            "<string>{}/.local/bin/etiage</string>",
            d.display()
        )));
        assert!(plist.contains("<string>daemon</string>"));
        assert!(!plist.contains("target"));
        assert!(plist.contains("<key>RunAtLoad</key>"));
        assert!(plist.contains("<key>KeepAlive</key>"));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn installer_a_blanc_ne_touche_a_rien() {
        let (d, binaire) = preparer();
        let out = installer(
            true,
            false,
            &d,
            &binaire,
            &d.join("data"),
            501,
            &poseur(Interdit),
        )
        .unwrap();
        assert!(out.contains("[à blanc]"));
        assert!(out.contains("etiage hook claude-code"));
        assert!(!d.join(".local/bin/etiage").exists());
        assert!(!d.join("Library/LaunchAgents").exists());
        assert!(!d.join(".claude").exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn le_parcours_a_blanc_annonce_les_commandes_sans_les_lancer() {
        let (d, binaire) = preparer();
        let poseur = poseur(Interdit);
        let serveur = serveur_mcp().unwrap();
        let out = installer(true, false, &d, &binaire, &d.join("data"), 501, &poseur).unwrap();
        for harnais in HARNAIS {
            match poseur.install_command(*harnais, &serveur) {
                Ok(commande) => {
                    let ligne = ligne_commande(&commande);
                    assert!(
                        out.contains(&format!("[à blanc] {ligne}")),
                        "{ligne} absent de {out}"
                    );
                }
                Err(Error::Unsupported { .. }) => {
                    assert!(
                        out.contains(&format!("{harnais} : ne prend pas")),
                        "{harnais} absent de {out}"
                    );
                }
                Err(e) => panic!("{harnais} : {e}"),
            }
        }
        assert!(out.contains("etiage hook claude-code"), "{out}");
        assert!(!d.join(".claude").exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn installer_pose_le_binaire_et_le_plist_sans_toucher_aux_harnais() {
        let (d, binaire) = preparer();
        let data = d.join("data");
        let out = installer(
            false,
            false,
            &d,
            &binaire,
            &data,
            501,
            &poseur(Script::nouveau(Politique::TousAbsents)),
        )
        .unwrap();
        assert!(d.join(".local/bin/etiage").exists());
        assert!(
            d.join("Library/LaunchAgents/com.clever-cloud.etiage.plist")
                .exists()
        );
        assert!(out.contains("claude : absent"), "{out}");
        assert!(!d.join(".claude").exists());
        assert!(!d.join(".codex").exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn l_installation_declare_le_serveur_sans_ecrire_les_fichiers_des_harnais() {
        let (d, binaire) = preparer();
        let script = Script::nouveau(Politique::SelonHarnais);
        let poseur = poseur(script.clone());
        let serveur = serveur_mcp().unwrap();
        let out = installer(false, false, &d, &binaire, &d.join("data"), 501, &poseur).unwrap();
        let appels = script.appels();
        let programmes: Vec<&str> = appels.iter().map(|l| l[0].as_str()).collect();
        assert_eq!(
            programmes,
            [
                "claude", "codex", "codex", "pi", "grok", "opencode", "vibe", "gemini", "cline",
                "amp"
            ]
        );
        let claude = poseur
            .install_command(Harness::ClaudeCode, &serveur)
            .unwrap();
        assert_eq!(appels[0][0], claude.program);
        assert_eq!(&appels[0][1..], claude.args.as_slice());
        assert_eq!(appels[1][2], "get");
        let codex = poseur.install_command(Harness::Codex, &serveur).unwrap();
        assert_eq!(&appels[2][1..], codex.args.as_slice());
        assert!(appels.iter().all(|l| l[0] != "q"), "{appels:?}");
        assert!(out.contains("claude : déjà déclaré"), "{out}");
        assert!(out.contains("codex : déclaré"), "{out}");
        assert!(out.contains("pi : remplacé"), "{out}");
        assert!(out.contains("q : ne prend pas"), "{out}");
        assert!(!d.join(".claude").exists());
        assert!(!d.join(".codex").exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_harnais_absent_laisse_le_binaire_et_le_plist() {
        let (d, binaire) = preparer();
        let script = Script::nouveau(Politique::GrokAbsent);
        let out = installer(
            false,
            false,
            &d,
            &binaire,
            &d.join("data"),
            501,
            &poseur(script.clone()),
        )
        .unwrap();
        assert!(out.contains("grok : absent"), "{out}");
        assert!(out.contains("claude : déclaré"), "{out}");
        assert!(script.appels().iter().any(|l| l[0] == "opencode"));
        assert!(d.join(".local/bin/etiage").exists());
        assert!(
            d.join("Library/LaunchAgents/com.clever-cloud.etiage.plist")
                .exists()
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn un_echec_de_commande_reste_dans_le_compte_rendu() {
        let (d, binaire) = preparer();
        let script = Script::nouveau(Politique::ClaudeEnEchec);
        let out = installer(
            false,
            false,
            &d,
            &binaire,
            &d.join("data"),
            501,
            &poseur(script.clone()),
        )
        .unwrap();
        assert!(out.contains("claude : échec"), "{out}");
        assert!(out.contains("nope"), "{out}");
        assert!(script.appels().iter().any(|l| l[0] == "pi"));
        assert!(d.join(".local/bin/etiage").exists());
        assert!(
            d.join("Library/LaunchAgents/com.clever-cloud.etiage.plist")
                .exists()
        );
        std::fs::remove_dir_all(&d).ok();
    }
}
