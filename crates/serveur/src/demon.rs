use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::anyhow;
use etiage_coeur::{
    Action, Demandeur, Echantillon, Element, Etat, Evenement, GIO, Genre, Inventaire, Moteur,
    Niveau, classer, decider, formater_duree,
};
use etiage_sondes::{
    Contexte, Historique, Horloge, Notifieur, SondeDisque, SondeProcessus, Trouve, faits, mesurer,
    parcours_complet, services,
};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

use super::config::Config;
use super::protocole;

/// Les sondes du démon, derrière leurs traits.
pub struct Sondes {
    pub disque: Arc<dyn SondeDisque>,
    pub processus: Arc<dyn SondeProcessus>,
    pub horloge: Arc<dyn Horloge>,
    pub notifieur: Arc<dyn Notifieur>,
}

/// L'index persistant : les répertoires trouvés par le dernier parcours complet.
#[derive(Serialize, Deserialize, Default)]
struct Index {
    trouves: Vec<Trouve>,
}

struct Inner {
    config: Config,
    sondes: Sondes,
    dossier: PathBuf,
    historique: Historique,
    moteur: Mutex<Moteur>,
    inventaire: Mutex<Inventaire>,
    index: Mutex<Vec<Trouve>>,
    en_cours: AtomicBool,
    annuler: AtomicBool,
    services: Vec<etiage_sondes::Service>,
    dernier_auto_s: Mutex<u64>,
    evenements: tokio::sync::broadcast::Sender<Evenement>,
}

/// Le démon : un tour de mesure toutes les `periode_s`, un serveur de commande
/// sur `127.0.0.1:port_cli`. Le serveur MCP est posé par-dessus (tâche 11).
pub struct Demon {
    inner: Arc<Inner>,
}

impl Demon {
    pub fn new(config: Config, sondes: Sondes, dossier: PathBuf) -> Self {
        let historique = Historique::new(dossier.clone());
        let maintenant = sondes.horloge.maintenant();
        // Au démarrage : relire l'historique récent, amorcer le moteur, purger.
        let passes =
            historique.lire_depuis(maintenant.saturating_sub(config.seuils.fenetre_longue_s));
        let mut moteur = Moteur::new(config.seuils);
        moteur.amorcer(&passes);
        if let Err(e) = historique.purger(maintenant) {
            tracing::warn!("purge de l'historique : {e}");
        }
        let index = charger_index(&dossier).unwrap_or_default();
        let services = services(&config.domicile);
        Self {
            inner: Arc::new(Inner {
                config,
                sondes,
                dossier,
                historique,
                moteur: Mutex::new(moteur),
                inventaire: Mutex::new(Inventaire::default()),
                index: Mutex::new(index),
                en_cours: AtomicBool::new(false),
                annuler: AtomicBool::new(false),
                services,
                dernier_auto_s: Mutex::new(0),
                evenements: tokio::sync::broadcast::channel(64).0,
            }),
        }
    }

    /// Un tour : mesure, moteur, historique, notifications, inventaire si dû.
    pub async fn tour(&self) -> Vec<Evenement> {
        let maintenant = self.inner.sondes.horloge.maintenant();
        let mesure = match self.inner.sondes.disque.mesurer() {
            Ok(m) => m,
            Err(e) => {
                // Une mesure en erreur est journalisée ; le tour est sauté.
                tracing::warn!("mesure disque en erreur : {e}");
                return Vec::new();
            }
        };
        let rustc = self.inner.sondes.processus.rustc();
        let e = Echantillon {
            instant: maintenant,
            libres: mesure.libres,
            total: mesure.total,
            rustc,
        };
        if let Err(err) = self.inner.historique.ajouter(&e) {
            tracing::warn!("écriture historique : {err}");
        }
        let events = self.inner.moteur.lock().unwrap().avancer(e);
        for ev in &events {
            // best effort : aucun abonné ne doit faire échouer un tour
            let _ = self.inner.evenements.send(ev.clone());
        }
        for ev in &events {
            match ev {
                Evenement::Montee { vers, .. } => self.notifier_pour(*vers),
                Evenement::Rappel { niveau } => self.notifier_pour(*niveau),
                Evenement::Descente { .. } => {} // jamais de notification à la descente
            }
        }
        // Inventaire automatique à chaque montée de niveau.
        if events.iter().any(|e| matches!(e, Evenement::Montee { .. })) {
            self.demander_inventaire(Demandeur::Automatique).await;
        }
        // Puis toutes les 3 600 s tant que le niveau est au moins Attention.
        let niveau = self.etat().map(|e| e.niveau);
        let declencher = {
            let mut dernier = self.inner.dernier_auto_s.lock().unwrap();
            if niveau.is_some_and(|n| n >= Niveau::Attention)
                && maintenant.saturating_sub(*dernier) >= 3_600
            {
                *dernier = maintenant;
                true
            } else {
                false
            }
        };
        if declencher {
            self.demander_inventaire(Demandeur::Automatique).await;
        }
        events
    }

    pub fn etat(&self) -> Option<Etat> {
        self.inner.moteur.lock().unwrap().etat()
    }

    pub fn inventaire(&self) -> Inventaire {
        self.inner.inventaire.lock().unwrap().clone()
    }

    /// Pose un inventaire (pour les tests).
    pub fn definir_inventaire(&self, inv: Inventaire) {
        *self.inner.inventaire.lock().unwrap() = inv;
    }

    /// Décide et, si l'action n'est pas `Rien`, lance l'inventaire dans un
    /// fil séparé. Un seul inventaire à la fois : une demande pendant qu'un
    /// autre tourne rend `Rien`.
    pub async fn demander_inventaire(&self, d: Demandeur) -> Action {
        let maintenant = self.inner.sondes.horloge.maintenant();
        let (age_complet, age_mesure, en_vague) = {
            let inv = self.inner.inventaire.lock().unwrap();
            let etat = self.inner.moteur.lock().unwrap().etat();
            (
                inv.complet_a.map(|c| maintenant.saturating_sub(c)),
                Some(maintenant.saturating_sub(inv.pris_a)),
                etat.is_some_and(|e| e.en_vague),
            )
        };
        let action = decider(d, en_vague, age_complet, age_mesure);
        if action == Action::Rien {
            return action;
        }
        if self.inner.en_cours.swap(true, Ordering::SeqCst) {
            return Action::Rien;
        }
        let inner = self.inner.clone();
        std::thread::spawn(move || executer_inventaire(inner, action, maintenant));
        action
    }

    pub fn historique(&self, depuis: u64) -> Vec<Echantillon> {
        self.inner.historique.lire_depuis(depuis)
    }

    pub fn acquitter(&self, pendant_s: u64) {
        let jusqu_a = self.inner.sondes.horloge.maintenant() + pendant_s;
        self.inner.moteur.lock().unwrap().acquitter(jusqu_a);
    }

    pub fn acquitte_jusqu_a(&self) -> Option<u64> {
        self.inner.moteur.lock().unwrap().acquitte_jusqu_a()
    }

    /// Heure actuelle du démon (pour les âges).
    pub fn maintenant(&self) -> u64 {
        self.inner.sondes.horloge.maintenant()
    }

    /// Canal des événements de niveau (montées, descentes, rappels).
    pub fn abonne_evenements(&self) -> tokio::sync::broadcast::Receiver<Evenement> {
        self.inner.evenements.subscribe()
    }

    /// Boucle : un tour toutes les `periode_s`, écoute du port de la commande.
    pub async fn servir(self: Arc<Self>) -> anyhow::Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", self.inner.config.port_cli))
            .await
            .map_err(|_| {
                anyhow!(
                    "etiage : un démon tourne déjà sur le port {}",
                    self.inner.config.port_cli
                )
            })?;
        tracing::info!("étiage écoute sur 127.0.0.1:{}", self.inner.config.port_cli);
        // Le serveur MCP tourne à côté, sur son propre port.
        let port_mcp = self.inner.config.port_mcp;
        let d = self.clone();
        tokio::spawn(async move {
            if let Err(e) = crate::mcp::servir_mcp(d, port_mcp).await {
                tracing::warn!("serveur MCP : {e}");
            }
        });
        // Inventaire initial.
        let d = self.clone();
        tokio::spawn(async move {
            d.demander_inventaire(Demandeur::Automatique).await;
        });
        let periode = Duration::from_secs(self.inner.config.periode_s);
        let mut ticker = tokio::time::interval(periode);
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    self.tour().await;
                }
                r = listener.accept() => match r {
                    Ok((stream, _)) => {
                        let d = self.clone();
                        tokio::spawn(async move {
                            protocole::gerer_connexion(d, stream).await;
                        });
                    }
                    Err(e) => tracing::warn!("accept : {e}"),
                },
            }
        }
    }

    /// Notification macOS d'une montée ou d'un rappel.
    fn notifier_pour(&self, niveau: Niveau) {
        let etat = self.etat();
        let (libres, restant) = etat
            .as_ref()
            .map(|e| (e.libres, e.restant_s))
            .unwrap_or((0, None));
        let mut corps = format!("{} Gio libres", libres / GIO);
        if let Some(r) = restant {
            corps += &format!(", environ {} restantes", formater_duree(r));
        }
        corps += ".";
        let inv = self.inner.inventaire.lock().unwrap();
        if let Some(top) = inv.elements.first() {
            corps += &format!(
                " Plus gros poste : {} ({} Gio).",
                nom_poste(Path::new(&top.chemin)),
                top.octets / GIO
            );
        }
        drop(inv);
        self.inner
            .sondes
            .notifieur
            .notifier(&format!("Disque : {}", niveau.nom()), &corps);
    }
}

/// Les deux derniers composants d'un chemin : « clever-ai-code-gen/integration ».
fn nom_poste(chemin: &Path) -> String {
    let mut composants: Vec<_> = chemin.components().rev().take(2).collect();
    composants.reverse();
    composants
        .iter()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn charger_index(dossier: &Path) -> Option<Vec<Trouve>> {
    let contenu = std::fs::read_to_string(dossier.join("inventaire.json")).ok()?;
    serde_json::from_str::<Index>(&contenu)
        .ok()
        .map(|i| i.trouves)
}

fn sauvegarder_index(dossier: &Path, trouves: &[Trouve]) {
    let index = Index {
        trouves: trouves.to_vec(),
    };
    if let Ok(json) = serde_json::to_string(&index)
        && let Err(e) = std::fs::write(dossier.join("inventaire.json"), json)
    {
        tracing::warn!("sauvegarde de l'index : {e}");
    }
}

/// Exécute un parcours complet ou un rafraîchissement, en priorité basse.
fn executer_inventaire(inner: Arc<Inner>, action: Action, maintenant: u64) {
    // Priorité basse : l'inventaire ne doit pas aggraver la charge mesurée.
    #[cfg(target_os = "macos")]
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0)
    };
    match action {
        Action::ParcoursComplet => {
            let parcours = parcours_complet(
                &inner.config.racines,
                &inner.config.domicile,
                &inner.annuler,
            );
            let mut partiel = parcours.partiel;
            let ctx = Contexte {
                compilations: inner.sondes.processus.repertoires_de_compilation(),
                services: inner.services.clone(),
            };
            let mut elements = Vec::new();
            let mut attente = 0u64;
            for t in &parcours.trouves {
                if inner.annuler.load(Ordering::Relaxed) {
                    break;
                }
                if !attendre_si_charge(&inner, &mut attente) {
                    partiel = true;
                    break;
                }
                let exclure = exclure_incrementals(&parcours.trouves, t);
                let Some((octets, mtime)) = mesurer(&t.chemin, &exclure, &inner.annuler) else {
                    continue; // disparu entre-temps
                };
                let f = faits(t, &ctx);
                let (famille, obstacles) = classer(&f);
                elements.push(Element {
                    chemin: t.chemin.to_string_lossy().into_owned(),
                    genre: t.genre,
                    octets,
                    derniere_ecriture: mtime,
                    famille,
                    obstacles,
                });
            }
            elements.sort_by_key(|e| std::cmp::Reverse(e.octets));
            {
                let mut index = inner.index.lock().unwrap();
                *index = parcours.trouves.clone();
                sauvegarder_index(&inner.dossier, &index);
            }
            let mut inv = inner.inventaire.lock().unwrap();
            inv.elements = elements;
            inv.pris_a = maintenant;
            inv.partiel = partiel;
            if !partiel {
                inv.complet_a = Some(maintenant);
            }
        }
        Action::Rafraichissement => {
            let trouves = inner.index.lock().unwrap().clone();
            let ctx = Contexte {
                compilations: inner.sondes.processus.repertoires_de_compilation(),
                services: inner.services.clone(),
            };
            let mut elements = Vec::new();
            let mut gardes = Vec::new();
            let mut attente = 0u64;
            let mut partiel = false;
            for t in &trouves {
                if inner.annuler.load(Ordering::Relaxed) {
                    break;
                }
                if !attendre_si_charge(&inner, &mut attente) {
                    partiel = true;
                    break;
                }
                let exclure = exclure_incrementals(&trouves, t);
                let Some((octets, mtime)) = mesurer(&t.chemin, &exclure, &inner.annuler) else {
                    continue; // le chemin a disparu : retiré de l'index
                };
                let f = faits(t, &ctx);
                let (famille, obstacles) = classer(&f);
                gardes.push(t.clone());
                elements.push(Element {
                    chemin: t.chemin.to_string_lossy().into_owned(),
                    genre: t.genre,
                    octets,
                    derniere_ecriture: mtime,
                    famille,
                    obstacles,
                });
            }
            elements.sort_by_key(|e| std::cmp::Reverse(e.octets));
            {
                let mut index = inner.index.lock().unwrap();
                *index = gardes;
                sauvegarder_index(&inner.dossier, &index);
            }
            let mut inv = inner.inventaire.lock().unwrap();
            inv.elements = elements;
            inv.pris_a = maintenant;
            if partiel {
                inv.partiel = true;
            }
        }
        Action::Rien => {}
    }
    inner.en_cours.store(false, Ordering::SeqCst);
}

/// Les `incremental` d'un élément, pour ne pas les compter deux fois.
fn exclure_incrementals(trouves: &[Trouve], t: &Trouve) -> Vec<PathBuf> {
    trouves
        .iter()
        .filter(|o| o.genre == Genre::Incremental && o.chemin.starts_with(&t.chemin))
        .map(|o| o.chemin.clone())
        .collect()
}

/// Entre deux répertoires, si la charge dépasse le seuil, attend 30 s.
/// Rend `false` après 10 minutes d'attente cumulée (l'appelant marque `partiel`).
fn attendre_si_charge(inner: &Inner, attente: &mut u64) -> bool {
    while inner.sondes.processus.charge() > inner.config.charge_max {
        std::thread::sleep(Duration::from_secs(30));
        *attente += 30;
        if *attente >= 600 {
            return false;
        }
    }
    true
}

impl Demon {
    /// Port d'écoute de la commande (pour les tests).
    pub fn etat_port_cli(&self) -> u16 {
        self.inner.config.port_cli
    }
}
