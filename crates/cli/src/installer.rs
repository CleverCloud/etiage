//! `etiage installer [--dry-run]` : pose le binaire et le LaunchAgent, charge
//! l'agent, puis affiche les blocs de configuration à ajouter à la main.
//!
//! etiage ne modifie pas lui-même les fichiers de configuration des harnais
//! (que d'autres sessions partagent) : il affiche seulement les blocs.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Identité publique du LaunchAgent.
///
/// launchd retrouve l'agent par cette chaîne. Un nom personnel lierait
/// chaque installation à un poste plutôt qu'au projet publié.
pub const LABEL: &str = "com.clever-cloud.etiage";
/// Port du serveur MCP affiché dans le bloc de configuration.
pub const PORT_MCP: u16 = 47_113;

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

/// Les deux blocs à ajouter à la main, affichés tels quels.
pub fn blocs_configuration() -> String {
    format!(
        r#"Ajoute à la main, dans la configuration de ton harnais :

1. Serveur MCP (Claude Code, à la racine du projet ou en user) :

   claude mcp add --transport http etiage http://127.0.0.1:{PORT_MCP}/mcp

2. Hook dans ~/.claude/settings.json (SessionStart et UserPromptSubmit) :

   "hooks": {{
     "SessionStart": [
       {{ "matcher": "", "hooks": [ {{ "type": "command", "command": "etiage hook claude-code" }} ] }}
     ],
     "UserPromptSubmit": [
       {{ "matcher": "", "hooks": [ {{ "type": "command", "command": "etiage hook claude-code" }} ] }}
     ]
   }}
"#
    )
}

/// Installe étiage. `a_blanc` : affiche ce qui serait fait sans rien toucher.
/// `charger` : lance launchctl (désactivé dans les tests).
pub fn installer(
    a_blanc: bool,
    charger: bool,
    domicile: &Path,
    binaire: &Path,
    dossier_donnees: &Path,
    uid: u32,
) -> Result<String, String> {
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
        out += &blocs_configuration();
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
    out += &blocs_configuration();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COMPTEUR: AtomicU32 = AtomicU32::new(0);

    fn tmp() -> PathBuf {
        let n = COMPTEUR.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("etiage-install-{}-{}", std::process::id(), n))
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
        let d = tmp();
        let binaire = d.join("etiage-binaire");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(&binaire, "binaire").unwrap();
        let out = installer(true, false, &d, &binaire, &d.join("data"), 501).unwrap();
        assert!(out.contains("[à blanc]"));
        assert!(!d.join(".local/bin/etiage").exists());
        assert!(!d.join("Library/LaunchAgents").exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn installer_pose_le_binaire_et_le_plist_sans_toucher_aux_harnais() {
        let d = tmp();
        let binaire = d.join("etiage-binaire");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(&binaire, "binaire").unwrap();
        let data = d.join("data");
        installer(false, false, &d, &binaire, &data, 501).unwrap();
        assert!(d.join(".local/bin/etiage").exists());
        assert!(
            d.join("Library/LaunchAgents/com.clever-cloud.etiage.plist")
                .exists()
        );
        // jamais de .claude/ créé : les blocs sont seulement affichés
        assert!(!d.join(".claude").exists());
        std::fs::remove_dir_all(&d).ok();
    }
}
