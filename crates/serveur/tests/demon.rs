//! Tests du démon avec des sondes doubles et une horloge pilotée à la main.

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use etiage_coeur::{
    Action, Demandeur, Echantillon, Element, Famille, GIO, Genre, Inventaire, Niveau,
};
use etiage_serveur::{Config, Demon, Sondes};
use etiage_sondes::{Horloge, Mesure, Notifieur, SondeDisque, SondeProcessus};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

static COMPTEUR: AtomicU32 = AtomicU32::new(0);

fn tmp() -> PathBuf {
    let n = COMPTEUR.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("etiage-demon-{}-{}", std::process::id(), n))
}

fn port_libre() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct DisqueDouble {
    courant: Mutex<Mesure>,
    erreurs: Mutex<VecDeque<io::Error>>,
}
impl SondeDisque for DisqueDouble {
    fn mesurer(&self) -> io::Result<Mesure> {
        if let Some(e) = self.erreurs.lock().unwrap().pop_front() {
            return Err(e);
        }
        Ok(*self.courant.lock().unwrap())
    }
}

struct ProcessusDouble {
    rustc: u32,
    charge: f64,
}
impl SondeProcessus for ProcessusDouble {
    fn rustc(&self) -> u32 {
        self.rustc
    }
    fn repertoires_de_compilation(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn charge(&self) -> f64 {
        self.charge
    }
}

struct HorlogeDouble {
    t: Mutex<u64>,
}
impl Horloge for HorlogeDouble {
    fn maintenant(&self) -> u64 {
        *self.t.lock().unwrap()
    }
}

#[derive(Default)]
struct NotifDouble {
    envois: Mutex<Vec<(String, String)>>,
}
impl Notifieur for NotifDouble {
    fn notifier(&self, titre: &str, corps: &str) {
        self.envois
            .lock()
            .unwrap()
            .push((titre.to_string(), corps.to_string()));
    }
}

struct Banc {
    demon: Arc<Demon>,
    disque: Arc<DisqueDouble>,
    horloge: Arc<HorlogeDouble>,
    notifs: Arc<NotifDouble>,
    dossier: PathBuf,
    racines: PathBuf,
}

fn banc(libres_gio: u64, rustc: u32, charge: f64, charge_max: f64) -> Banc {
    let dossier = tmp();
    let racines = dossier.join("racines");
    std::fs::create_dir_all(&racines).unwrap();
    let config = Config {
        racines: vec![racines.clone()],
        domicile: dossier.clone(),
        volume: PathBuf::from("/System/Volumes/Data"),
        port_cli: port_libre(),
        port_mcp: port_libre(),
        charge_max,
        ..Default::default()
    };
    let disque = Arc::new(DisqueDouble {
        courant: Mutex::new(Mesure {
            libres: libres_gio * GIO,
            total: 1_862 * GIO,
        }),
        erreurs: Mutex::new(VecDeque::new()),
    });
    let horloge = Arc::new(HorlogeDouble {
        t: Mutex::new(1_800_000_000),
    });
    let notifs = Arc::new(NotifDouble::default());
    let processus = Arc::new(ProcessusDouble { rustc, charge });
    let sondes = Sondes {
        disque: disque.clone(),
        processus,
        horloge: horloge.clone(),
        notifieur: notifs.clone(),
    };
    let demon = Arc::new(Demon::new(config, sondes, dossier.clone()));
    Banc {
        demon,
        disque,
        horloge,
        notifs,
        dossier,
        racines,
    }
}

fn poser_libres(b: &Banc, gio: u64) {
    *b.disque.courant.lock().unwrap() = Mesure {
        libres: gio * GIO,
        total: 1_862 * GIO,
    };
}

fn poser_temps(b: &Banc, t: u64) {
    *b.horloge.t.lock().unwrap() = t;
}

#[tokio::test]
async fn une_montee_envoie_une_notification() {
    let b = banc(290, 0, 0.0, 60.0);
    let events = b.demon.tour().await;
    assert!(events.iter().any(|e| matches!(
        e,
        etiage_coeur::Evenement::Montee {
            vers: Niveau::Attention,
            ..
        }
    )));
    let envois = b.notifs.envois.lock().unwrap();
    assert_eq!(envois.len(), 1);
    assert_eq!(envois[0].0, "Disque : attention");
    assert!(envois[0].1.contains("290 Gio libres"), "{}", envois[0].1);
    std::fs::remove_dir_all(&b.dossier).ok();
}

#[tokio::test]
async fn une_descente_n_envoie_pas_de_notification() {
    let b = banc(290, 0, 0.0, 60.0);
    b.demon.tour().await; // montée à t0
    for i in 1..=23 {
        poser_temps(&b, 1_800_000_000 + i * 30);
        poser_libres(&b, 310);
        b.demon.tour().await; // descente à t0 + 600 s
    }
    let envois = b.notifs.envois.lock().unwrap();
    assert_eq!(envois.len(), 1, "{envois:?}");
    std::fs::remove_dir_all(&b.dossier).ok();
}

#[tokio::test]
async fn chaque_tour_ecrit_un_echantillon() {
    let b = banc(400, 0, 0.0, 60.0);
    for i in 0..3 {
        poser_temps(&b, 1_800_000_000 + i * 30);
        b.demon.tour().await;
    }
    let h = etiage_sondes::Historique::new(b.dossier.clone());
    assert_eq!(h.lire_depuis(0).len(), 3);
    std::fs::remove_dir_all(&b.dossier).ok();
}

#[tokio::test]
async fn une_erreur_de_mesure_ne_tue_pas_le_demon() {
    let b = banc(400, 0, 0.0, 60.0);
    b.disque
        .erreurs
        .lock()
        .unwrap()
        .push_back(io::Error::other("boom"));
    let e1 = b.demon.tour().await;
    assert!(e1.is_empty());
    assert!(b.demon.etat().is_none());
    poser_temps(&b, 1_800_000_030);
    b.demon.tour().await;
    assert!(b.demon.etat().is_some());
    std::fs::remove_dir_all(&b.dossier).ok();
}

#[tokio::test]
async fn le_demon_reprend_ses_fenetres_au_redemarrage() {
    let dossier = tmp();
    std::fs::create_dir_all(&dossier).unwrap();
    let h = etiage_sondes::Historique::new(dossier.clone());
    h.ajouter(&Echantillon {
        instant: 3_300,
        libres: 390 * GIO,
        total: 1_862 * GIO,
        rustc: 0,
    })
    .unwrap();
    h.ajouter(&Echantillon {
        instant: 3_360,
        libres: 385 * GIO,
        total: 1_862 * GIO,
        rustc: 0,
    })
    .unwrap();

    let config = Config {
        racines: vec![dossier.join("racines")],
        domicile: dossier.clone(),
        port_cli: port_libre(),
        port_mcp: port_libre(),
        ..Default::default()
    };
    let disque = Arc::new(DisqueDouble {
        courant: Mutex::new(Mesure {
            libres: 380 * GIO,
            total: 1_862 * GIO,
        }),
        erreurs: Mutex::new(VecDeque::new()),
    });
    let horloge = Arc::new(HorlogeDouble {
        t: Mutex::new(3_600),
    });
    let sondes = Sondes {
        disque,
        processus: Arc::new(ProcessusDouble {
            rustc: 0,
            charge: 0.0,
        }),
        horloge: horloge.clone(),
        notifieur: Arc::new(NotifDouble::default()),
    };
    let demon = Arc::new(Demon::new(config, sondes, dossier.clone()));
    demon.tour().await;
    let etat = demon.etat().unwrap();
    assert!(
        etat.debit_court.is_some(),
        "débit court attendu après amorçage : {etat:?}"
    );
    std::fs::remove_dir_all(&dossier).ok();
}

#[tokio::test]
async fn le_protocole_etat_repond_en_json() {
    let b = banc(400, 0, 0.0, 60.0);
    let port = b.demon.etat_port_cli();
    let handle = tokio::spawn(b.demon.clone().servir());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream
        .write_all(b"{\"command\":\"state\"}\n")
        .await
        .unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let rep: serde_json::Value = serde_json::from_slice(&buf).unwrap();
    assert!(rep.get("state").is_some());
    assert_eq!(rep["state"]["niveau"], "ok");
    assert!(rep.get("top_items").is_some());
    handle.abort();
    std::fs::remove_dir_all(&b.dossier).ok();
}

#[tokio::test]
async fn l_etat_repond_en_moins_de_50_ms_pendant_un_inventaire() {
    // Charge au-dessus du seuil : l'inventaire attend 30 s avant de mesurer.
    let b = banc(400, 0, 999.0, 0.0);
    let p = b.racines.join("p");
    std::fs::create_dir_all(p.join("target/release")).unwrap();
    std::fs::write(p.join("Cargo.toml"), "").unwrap();
    std::fs::write(p.join("target/release/x"), vec![0u8; 1024]).unwrap();
    let port = b.demon.etat_port_cli();
    let handle = tokio::spawn(b.demon.clone().servir());
    // L'inventaire initial tourne et bloque sur la charge (999 > 0) : il attend.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let debut = Instant::now();
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream
        .write_all(b"{\"command\":\"state\"}\n")
        .await
        .unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let ecoule = debut.elapsed();
    assert!(ecoule < Duration::from_millis(50), "etat a mis {ecoule:?}");
    handle.abort();
    std::fs::remove_dir_all(&b.dossier).ok();
}

#[tokio::test]
async fn un_second_demon_refuse_de_demarrer() {
    let b = banc(400, 0, 0.0, 60.0);
    let port = b.demon.etat_port_cli();
    let handle = tokio::spawn(b.demon.clone().servir());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let config = Config {
        racines: vec![b.racines.clone()],
        domicile: b.dossier.clone(),
        port_cli: port,
        port_mcp: port_libre(),
        ..Default::default()
    };
    let sondes = Sondes {
        disque: Arc::new(DisqueDouble {
            courant: Mutex::new(Mesure {
                libres: 400 * GIO,
                total: 1_862 * GIO,
            }),
            erreurs: Mutex::new(VecDeque::new()),
        }),
        processus: Arc::new(ProcessusDouble {
            rustc: 0,
            charge: 0.0,
        }),
        horloge: Arc::new(HorlogeDouble {
            t: Mutex::new(1_800_000_000),
        }),
        notifieur: Arc::new(NotifDouble::default()),
    };
    let demon2 = Arc::new(Demon::new(config, sondes, tmp()));
    let r = demon2.servir().await;
    assert!(r.is_err());
    assert!(r.unwrap_err().to_string().contains("tourne déjà"));
    handle.abort();
    std::fs::remove_dir_all(&b.dossier).ok();
}

#[tokio::test]
async fn la_notification_nomme_le_plus_gros_poste() {
    let b = banc(290, 0, 0.0, 60.0);
    let maintenant = *b.horloge.t.lock().unwrap();
    b.demon.definir_inventaire(Inventaire {
        pris_a: maintenant,
        complet_a: Some(maintenant),
        partiel: false,
        elements: vec![Element {
            chemin: "/x/clever-ai-code-gen/integration".into(),
            genre: Genre::Target,
            octets: 101 * GIO,
            derniere_ecriture: 0,
            famille: Famille::SansObstacleConnu,
            obstacles: vec![],
        }],
    });
    b.demon.tour().await;
    let envois = b.notifs.envois.lock().unwrap();
    assert_eq!(envois.len(), 1);
    assert!(
        envois[0]
            .1
            .contains("clever-ai-code-gen/integration (101 Gio)"),
        "{}",
        envois[0].1
    );
    std::fs::remove_dir_all(&b.dossier).ok();
}

#[tokio::test]
async fn pas_d_inventaire_complet_en_vague() {
    let b = banc(290, 30, 0.0, 60.0);
    b.demon.tour().await; // t0 : montée, vague pas encore établie
    poser_temps(&b, 1_800_000_030);
    b.demon.tour().await; // t0+30 : vague établie (30 rustc deux fois)
    assert!(b.demon.etat().unwrap().en_vague);
    let action = b.demon.demander_inventaire(Demandeur::Automatique).await;
    assert_ne!(
        action,
        Action::ParcoursComplet,
        "pas de parcours complet en vague"
    );
    std::fs::remove_dir_all(&b.dossier).ok();
}

/// rustc dépasse déjà le seuil au démarrage : le moteur n'a pas encore
/// deux échantillons, mais un parcours complet irait quand même marcher
/// sur le disque pendant la compilation.
#[tokio::test]
async fn rustc_deja_eleve_ne_declenche_pas_de_parcours_complet() {
    let b = banc(400, 30, 0.0, 60.0);
    let action = b.demon.demander_inventaire(Demandeur::Automatique).await;
    assert_ne!(
        action,
        Action::ParcoursComplet,
        "rustc déjà au-dessus du seuil : pas de parcours complet"
    );
    std::fs::remove_dir_all(&b.dossier).ok();
}

fn ecrire_index(dossier: &std::path::Path, chemins: &[std::path::PathBuf]) {
    let trouves: Vec<serde_json::Value> = chemins
        .iter()
        .map(|c| {
            serde_json::json!({
                "chemin": c.to_string_lossy(),
                "genre": "Target",
                "projet": null,
            })
        })
        .collect();
    std::fs::write(
        dossier.join("inventaire.json"),
        serde_json::json!({ "trouves": trouves }).to_string(),
    )
    .unwrap();
}

async fn attendre_fin_inventaire(demon: &Demon, pris_avant: u64) {
    let debut = Instant::now();
    loop {
        if demon.inventaire().pris_a != pris_avant {
            return;
        }
        if debut.elapsed() > Duration::from_secs(3) {
            panic!("l'inventaire n'a pas fini");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Une racine absente rend le parcours partiel : les éléments déjà connus
/// sous cette racine restent servis.
#[tokio::test]
async fn un_parcours_partiel_garde_les_elements_sous_une_racine_absente() {
    let dossier = tmp();
    let racine_ok = dossier.join("ok");
    let racine_absente = dossier.join("absent");
    std::fs::create_dir_all(&racine_ok).unwrap();
    let connu = racine_absente.join("proj/target");
    ecrire_index(&dossier, std::slice::from_ref(&connu));
    let config = Config {
        racines: vec![racine_ok, racine_absente],
        domicile: dossier.clone(),
        volume: PathBuf::from("/System/Volumes/Data"),
        port_cli: port_libre(),
        port_mcp: port_libre(),
        charge_max: 60.0,
        ..Default::default()
    };
    let demon = Demon::new(
        config,
        Sondes {
            disque: Arc::new(DisqueDouble {
                courant: Mutex::new(Mesure {
                    libres: 400 * GIO,
                    total: 1_862 * GIO,
                }),
                erreurs: Mutex::new(VecDeque::new()),
            }),
            processus: Arc::new(ProcessusDouble {
                rustc: 0,
                charge: 0.0,
            }),
            horloge: Arc::new(HorlogeDouble {
                t: Mutex::new(1_800_000_000),
            }),
            notifieur: Arc::new(NotifDouble::default()),
        },
        dossier.clone(),
    );
    demon.definir_inventaire(Inventaire {
        pris_a: 0,
        complet_a: None,
        partiel: false,
        elements: vec![Element {
            chemin: connu.to_string_lossy().into_owned(),
            genre: Genre::Target,
            octets: 5 * GIO,
            derniere_ecriture: 0,
            famille: Famille::SansObstacleConnu,
            obstacles: vec![],
        }],
    });
    let action = demon.demander_inventaire(Demandeur::Automatique).await;
    assert_eq!(action, Action::ParcoursComplet);
    attendre_fin_inventaire(&demon, 0).await;
    let inv = demon.inventaire();
    assert!(inv.partiel, "racine absente : parcours partiel");
    assert!(inv.complet_a.is_none());
    assert!(
        inv.elements
            .iter()
            .any(|e| e.chemin == connu.to_string_lossy()),
        "l'élément sous la racine non lue doit rester, obtenu : {inv:?}"
    );
    std::fs::remove_dir_all(&dossier).ok();
}

/// La charge coupe la mesure avant la fin : l'index déjà connu ne doit
/// pas être remplacé par le préfixe remesuré.
#[tokio::test]
async fn une_interruption_de_charge_garde_l_index() {
    let dossier = tmp();
    let racines = dossier.join("racines");
    std::fs::create_dir_all(&racines).unwrap();
    let a = dossier.join("a");
    let b = dossier.join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("f"), "a").unwrap();
    std::fs::write(b.join("f"), "b").unwrap();
    ecrire_index(&dossier, &[a.clone(), b.clone()]);
    let maintenant = 1_800_000_000u64;
    let config = Config {
        racines: vec![racines],
        domicile: dossier.clone(),
        volume: PathBuf::from("/System/Volumes/Data"),
        port_cli: port_libre(),
        port_mcp: port_libre(),
        charge_max: 60.0,
        // 0 : la coupure est immédiate, le test n'attend pas dix minutes.
        pause_charge_s: 0,
        ..Default::default()
    };
    let demon = Demon::new(
        config,
        Sondes {
            disque: Arc::new(DisqueDouble {
                courant: Mutex::new(Mesure {
                    libres: 400 * GIO,
                    total: 1_862 * GIO,
                }),
                erreurs: Mutex::new(VecDeque::new()),
            }),
            processus: Arc::new(ProcessusDouble {
                rustc: 0,
                charge: 100.0,
            }),
            horloge: Arc::new(HorlogeDouble {
                t: Mutex::new(maintenant),
            }),
            notifieur: Arc::new(NotifDouble::default()),
        },
        dossier.clone(),
    );
    let pris_avant = maintenant - 1_000;
    demon.definir_inventaire(Inventaire {
        pris_a: pris_avant,
        complet_a: Some(maintenant),
        partiel: false,
        elements: vec![
            Element {
                chemin: a.to_string_lossy().into_owned(),
                genre: Genre::Target,
                octets: 4 * GIO,
                derniere_ecriture: 1,
                famille: Famille::SansObstacleConnu,
                obstacles: vec![],
            },
            Element {
                chemin: b.to_string_lossy().into_owned(),
                genre: Genre::Target,
                octets: 2 * GIO,
                derniere_ecriture: 1,
                famille: Famille::SansObstacleConnu,
                obstacles: vec![],
            },
        ],
    });
    let action = demon.demander_inventaire(Demandeur::Automatique).await;
    assert_eq!(action, Action::Rafraichissement);
    attendre_fin_inventaire(&demon, pris_avant).await;
    let inv = demon.inventaire();
    assert!(inv.partiel);
    let mut chemins: Vec<&str> = inv.elements.iter().map(|e| e.chemin.as_str()).collect();
    chemins.sort();
    let mut attendus = vec![
        a.to_string_lossy().into_owned(),
        b.to_string_lossy().into_owned(),
    ];
    attendus.sort();
    assert_eq!(chemins, attendus, "les deux postes connus restent servis");
    std::fs::remove_dir_all(&dossier).ok();
}

/// Un parcours complet déjà en train de mesurer est coupé dès que rustc
/// dépasse le seuil. Les tailles déjà connues restent servies.
#[tokio::test]
async fn une_vague_annule_le_parcours_deja_lance() {
    let dossier = tmp();
    let racines = dossier.join("racines");
    let projet = racines.join("proj");
    let target = projet.join("target");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(projet.join("Cargo.toml"), "[package]\nname=\"p\"\n").unwrap();
    std::fs::write(target.join("f"), "x").unwrap();
    ecrire_index(&dossier, std::slice::from_ref(&target));
    let maintenant = 1_800_000_000u64;
    let rustc = Arc::new(AtomicU32::new(0));
    let demon = Demon::new(
        Config {
            racines: vec![racines],
            domicile: dossier.clone(),
            volume: PathBuf::from("/System/Volumes/Data"),
            port_cli: port_libre(),
            port_mcp: port_libre(),
            charge_max: 60.0,
            pause_charge_s: 1,
            ..Default::default()
        },
        Sondes {
            disque: Arc::new(DisqueDouble {
                courant: Mutex::new(Mesure {
                    libres: 400 * GIO,
                    total: 1_862 * GIO,
                }),
                erreurs: Mutex::new(VecDeque::new()),
            }),
            processus: Arc::new(ProcessusPilotable {
                rustc: rustc.clone(),
                charge: 100.0,
            }),
            horloge: Arc::new(HorlogeDouble {
                t: Mutex::new(maintenant),
            }),
            notifieur: Arc::new(NotifDouble::default()),
        },
        dossier.clone(),
    );
    demon.definir_inventaire(Inventaire {
        pris_a: 0,
        complet_a: None,
        partiel: false,
        elements: vec![Element {
            chemin: target.to_string_lossy().into_owned(),
            genre: Genre::Target,
            octets: 7 * GIO,
            derniere_ecriture: 1,
            famille: Famille::SansObstacleConnu,
            obstacles: vec![],
        }],
    });
    let action = demon.demander_inventaire(Demandeur::Automatique).await;
    assert_eq!(action, Action::ParcoursComplet);
    tokio::time::sleep(Duration::from_millis(100)).await;
    rustc.store(30, Ordering::SeqCst);
    demon.tour().await;
    attendre_fin_inventaire(&demon, 0).await;
    let inv = demon.inventaire();
    assert!(inv.partiel, "le parcours annulé reste partiel");
    assert!(
        inv.elements
            .iter()
            .any(|e| e.chemin == target.to_string_lossy() && e.octets == 7 * GIO),
        "la taille connue reste servie : {inv:?}"
    );
    std::fs::remove_dir_all(&dossier).ok();
}

struct ProcessusPilotable {
    rustc: Arc<AtomicU32>,
    charge: f64,
}
impl SondeProcessus for ProcessusPilotable {
    fn rustc(&self) -> u32 {
        self.rustc.load(Ordering::SeqCst)
    }
    fn repertoires_de_compilation(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn charge(&self) -> f64 {
        self.charge
    }
}
