//! Tests du serveur MCP avec un vrai client rmcp, contre un démon à sondes doubles.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use etiage_coeur::{Echantillon, GIO};
use etiage_serveur::{Config, Demon, Sondes, servir_mcp};
use etiage_sondes::{Historique, Horloge, Mesure, Notifieur, SondeDisque, SondeProcessus};
use rmcp::model::{CallToolRequestParams, ReadResourceRequestParams};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::{ClientLifecycleMode, ClientServiceExt, ServiceExt};

static COMPTEUR: AtomicU32 = AtomicU32::new(0);

fn tmp() -> PathBuf {
    let n = COMPTEUR.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("etiage-mcp-{}-{}", std::process::id(), n))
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
}
impl SondeDisque for DisqueDouble {
    fn mesurer(&self) -> io::Result<Mesure> {
        Ok(*self.courant.lock().unwrap())
    }
}

struct ProcessusDouble {
    rustc: u32,
}
impl SondeProcessus for ProcessusDouble {
    fn rustc(&self) -> u32 {
        self.rustc
    }
    fn repertoires_de_compilation(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn charge(&self) -> f64 {
        0.0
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

struct NotifDouble;
impl Notifieur for NotifDouble {
    fn notifier(&self, _titre: &str, _corps: &str) {}
}

fn demon_sur(
    dossier: &PathBuf,
    libres_gio: u64,
    port_mcp: u16,
) -> (Arc<Demon>, Arc<HorlogeDouble>) {
    std::fs::create_dir_all(dossier).unwrap();
    let config = Config {
        racines: vec![dossier.join("racines")],
        domicile: dossier.clone(),
        volume: PathBuf::from("/System/Volumes/Data"),
        port_cli: port_libre(),
        port_mcp,
        ..Default::default()
    };
    std::fs::create_dir_all(dossier.join("racines")).unwrap();
    let disque = Arc::new(DisqueDouble {
        courant: Mutex::new(Mesure {
            libres: libres_gio * GIO,
            total: 1_862 * GIO,
        }),
    });
    let horloge = Arc::new(HorlogeDouble {
        t: Mutex::new(1_800_000_000),
    });
    let sondes = Sondes {
        disque,
        processus: Arc::new(ProcessusDouble { rustc: 0 }),
        horloge: horloge.clone(),
        notifieur: Arc::new(NotifDouble),
    };
    (
        Arc::new(Demon::new(config, sondes, dossier.clone())),
        horloge,
    )
}

async fn client(port: u16) -> rmcp::service::RunningService<rmcp::RoleClient, ()> {
    let transport = StreamableHttpClientTransport::from_uri(format!("http://127.0.0.1:{port}/mcp"));
    ().serve(transport).await.expect("connexion MCP")
}

fn appel_outil(nom: &str, args: serde_json::Value) -> CallToolRequestParams {
    let mut p = CallToolRequestParams::default();
    p.name = std::borrow::Cow::Owned(nom.to_string());
    p.arguments = args.as_object().cloned();
    p
}

fn texte_json(resultat: &rmcp::model::CallToolResult) -> serde_json::Value {
    let texte = resultat.content[0]
        .as_text()
        .expect("contenu texte")
        .text
        .clone();
    serde_json::from_str(&texte).expect("JSON dans le contenu")
}

#[tokio::test]
async fn les_trois_outils_sont_listes() {
    let d = tmp();
    let port = port_libre();
    let (demon, _h) = demon_sur(&d, 400, port);
    let handle = tokio::spawn(servir_mcp(demon, port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let client = client(port).await;
    let tools = client.list_tools(None).await.unwrap();
    let mut noms: Vec<&str> = tools.tools.iter().map(|t| t.name.as_ref()).collect();
    noms.sort();
    assert_eq!(noms, vec!["disk_history", "disk_recoverable", "disk_state"]);
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn disk_state_rend_le_niveau_et_les_plus_gros_postes() {
    let d = tmp();
    let port = port_libre();
    let (demon, _h) = demon_sur(&d, 290, port);
    let handle = tokio::spawn(servir_mcp(demon.clone(), port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    demon.tour().await; // un premier échantillon établit le niveau
    let client = client(port).await;
    let r = client
        .call_tool(appel_outil("disk_state", serde_json::json!({})))
        .await
        .unwrap();
    let v = texte_json(&r);
    assert_eq!(v["state"]["niveau"], "attention");
    assert!(v["top_items"].as_array().unwrap().len() <= 3);
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn l_age_inventaire_est_null_tant_quaucun_inventaire_n_a_ete_fait() {
    let d = tmp();
    let port = port_libre();
    // pas de tour() : aucun inventaire automatique ne se déclenche
    let (demon, _h) = demon_sur(&d, 400, port);
    let handle = tokio::spawn(servir_mcp(demon, port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let client = client(port).await;
    let r = client
        .call_tool(appel_outil("disk_state", serde_json::json!({})))
        .await
        .unwrap();
    let v = texte_json(&r);
    // pris_a == 0 : l'âge serait un nombre absurde, il doit être null
    assert!(v["inventory_age_s"].is_null());
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn l_age_inventaire_est_un_nombre_apres_un_inventaire() {
    let d = tmp();
    let port = port_libre();
    let (demon, h) = demon_sur(&d, 400, port);
    let handle = tokio::spawn(servir_mcp(demon.clone(), port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let t0 = *h.t.lock().unwrap();
    demon.definir_inventaire(etiage_coeur::Inventaire {
        pris_a: t0,
        complet_a: Some(t0),
        ..Default::default()
    });
    *h.t.lock().unwrap() += 60; // 60 s plus tard
    let client = client(port).await;
    let r = client
        .call_tool(appel_outil("disk_state", serde_json::json!({})))
        .await
        .unwrap();
    let v = texte_json(&r);
    assert_eq!(v["inventory_age_s"], 60);
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn refresh_ne_declenche_qu_un_rafraichissement_par_quart_d_heure() {
    let d = tmp();
    let port = port_libre();
    let (demon, h) = demon_sur(&d, 400, port);
    let handle = tokio::spawn(servir_mcp(demon.clone(), port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let client = client(port).await;
    let r1 = client
        .call_tool(appel_outil(
            "disk_recoverable",
            serde_json::json!({"refresh": true}),
        ))
        .await
        .unwrap();
    assert_eq!(texte_json(&r1)["action"], "rafraichissement");
    // poser pris_a comme le ferait le rafraîchissement (déterministe, même sous forte charge)
    let t0 = *h.t.lock().unwrap();
    demon.definir_inventaire(etiage_coeur::Inventaire {
        pris_a: t0,
        complet_a: Some(t0),
        ..Default::default()
    });
    *h.t.lock().unwrap() += 60; // 60 s plus tard
    let r2 = client
        .call_tool(appel_outil(
            "disk_recoverable",
            serde_json::json!({"refresh": true}),
        ))
        .await
        .unwrap();
    assert_eq!(texte_json(&r2)["action"], "rien");
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn l_historique_est_borne_a_200_points() {
    let d = tmp();
    let port = port_libre();
    let (demon, h) = demon_sur(&d, 400, port);
    // 2 880 échantillons sur 24 h
    let hist = Historique::new(d.clone());
    let t0 = 1_800_000_000u64;
    for i in 0..2_880u64 {
        hist.ajouter(&Echantillon {
            instant: t0 + i * 30,
            libres: 400 * GIO - i,
            total: 1_862 * GIO,
            rustc: 0,
        })
        .unwrap();
    }
    *h.t.lock().unwrap() = t0 + 2_880 * 30;
    let handle = tokio::spawn(servir_mcp(demon, port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let client = client(port).await;
    let r = client
        .call_tool(appel_outil(
            "disk_history",
            serde_json::json!({"hours": 24}),
        ))
        .await
        .unwrap();
    let v = texte_json(&r);
    assert!(
        v["points"].as_array().unwrap().len() <= 200,
        "{}",
        v["points"].as_array().unwrap().len()
    );
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

#[tokio::test]
async fn la_ressource_etat_est_lisible() {
    let d = tmp();
    let port = port_libre();
    let (demon, _h) = demon_sur(&d, 290, port);
    let handle = tokio::spawn(servir_mcp(demon, port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let client = client(port).await;
    let r = client
        .call_tool(appel_outil("disk_state", serde_json::json!({})))
        .await
        .unwrap();
    let niveau_outil = texte_json(&r)["state"]["niveau"].clone();
    let res = client
        .read_resource(ReadResourceRequestParams::new("etiage://state"))
        .await
        .unwrap();
    let texte = match &res.contents[0] {
        rmcp::model::ResourceContents::TextResourceContents { text, .. } => text.clone(),
        _ => panic!("contenu texte attendu"),
    };
    let v: serde_json::Value = serde_json::from_str(&texte).unwrap();
    assert_eq!(v["state"]["niveau"], niveau_outil);
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

/// Un client du protocole avec `resources/subscribe` qui se désabonne
/// ne doit plus recevoir `resources/updated`.
#[tokio::test]
async fn un_client_desabonne_ne_recoit_plus_les_mises_a_jour() {
    let d = tmp();
    let port = port_libre();
    std::fs::create_dir_all(d.join("racines")).unwrap();
    let disque = Arc::new(DisqueDouble {
        courant: Mutex::new(Mesure {
            libres: 400 * GIO,
            total: 1_862 * GIO,
        }),
    });
    let horloge = Arc::new(HorlogeDouble {
        t: Mutex::new(1_800_000_000),
    });
    let demon = Arc::new(Demon::new(
        Config {
            racines: vec![d.join("racines")],
            domicile: d.clone(),
            volume: PathBuf::from("/System/Volumes/Data"),
            port_cli: port_libre(),
            port_mcp: port,
            ..Default::default()
        },
        Sondes {
            disque: disque.clone(),
            processus: Arc::new(ProcessusDouble { rustc: 0 }),
            horloge: horloge.clone(),
            notifieur: Arc::new(NotifDouble),
        },
        d.clone(),
    ));
    let handle = tokio::spawn(servir_mcp(demon.clone(), port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let compteur = Arc::new(AtomicU32::new(0));
    let transport = StreamableHttpClientTransport::from_uri(format!("http://127.0.0.1:{port}/mcp"));
    let client = CompteurMaj {
        n: compteur.clone(),
    }
    .serve(transport)
    .await
    .expect("connexion MCP");
    #[allow(deprecated)]
    client
        .subscribe(rmcp::model::SubscribeRequestParams::new("etiage://state"))
        .await
        .expect("abonnement");
    *disque.courant.lock().unwrap() = Mesure {
        libres: 290 * GIO,
        total: 1_862 * GIO,
    };
    demon.tour().await;
    let debut = std::time::Instant::now();
    while compteur.load(Ordering::SeqCst) < 1 {
        if debut.elapsed() > Duration::from_secs(2) {
            panic!(
                "aucune notification après l'abonnement (n={})",
                compteur.load(Ordering::SeqCst)
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    #[allow(deprecated)]
    client
        .unsubscribe(rmcp::model::UnsubscribeRequestParams::new("etiage://state"))
        .await
        .expect("désabonnement");
    *horloge.t.lock().unwrap() += 30;
    *disque.courant.lock().unwrap() = Mesure {
        libres: 140 * GIO,
        total: 1_862 * GIO,
    };
    demon.tour().await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        compteur.load(Ordering::SeqCst),
        1,
        "le client désabonné a encore reçu une mise à jour"
    );
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}

struct CompteurMaj {
    n: Arc<AtomicU32>,
}

impl rmcp::ClientHandler for CompteurMaj {
    fn get_info(&self) -> rmcp::model::ClientConfig {
        rmcp::model::ClientConfig::default()
            .with_protocol_version(rmcp::model::ProtocolVersion::V_2025_06_18)
    }

    fn on_resource_updated(
        &self,
        _params: rmcp::model::ResourceUpdatedNotificationParam,
        _context: rmcp::service::NotificationContext<rmcp::RoleClient>,
    ) -> impl std::future::Future<Output = ()> + Send {
        self.n.fetch_add(1, Ordering::SeqCst);
        std::future::ready(())
    }
}

/// Protocole 2026-07-28 : `subscriptions/listen` reçoit l'état tant que
/// l'écoute est ouverte, et plus rien après son annulation.
#[tokio::test]
async fn une_ecoute_annulee_ne_recoit_plus_de_mise_a_jour() {
    let d = tmp();
    let port = port_libre();
    std::fs::create_dir_all(d.join("racines")).unwrap();
    let disque = Arc::new(DisqueDouble {
        courant: Mutex::new(Mesure {
            libres: 400 * GIO,
            total: 1_862 * GIO,
        }),
    });
    let horloge = Arc::new(HorlogeDouble {
        t: Mutex::new(1_800_000_000),
    });
    let demon = Arc::new(Demon::new(
        Config {
            racines: vec![d.join("racines")],
            domicile: d.clone(),
            volume: PathBuf::from("/System/Volumes/Data"),
            port_cli: port_libre(),
            port_mcp: port,
            ..Default::default()
        },
        Sondes {
            disque: disque.clone(),
            processus: Arc::new(ProcessusDouble { rustc: 0 }),
            horloge: horloge.clone(),
            notifieur: Arc::new(NotifDouble),
        },
        d.clone(),
    ));
    let handle = tokio::spawn(servir_mcp(demon.clone(), port));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let transport = StreamableHttpClientTransport::from_uri(format!("http://127.0.0.1:{port}/mcp"));
    let client = rmcp::model::ClientConfig::default()
        .serve_with_lifecycle(
            transport,
            ClientLifecycleMode::Discover {
                preferred_versions: vec![rmcp::model::ProtocolVersion::V_2026_07_28],
            },
        )
        .await
        .expect("connexion MCP");
    let mut ecoute = client
        .listen(
            rmcp::model::SubscriptionFilter::builder()
                .resource_subscriptions(["etiage://state"])
                .build(),
        )
        .await
        .expect("écoute de etiage://state");
    *disque.courant.lock().unwrap() = Mesure {
        libres: 290 * GIO,
        total: 1_862 * GIO,
    };
    demon.tour().await;
    let premiere = tokio::time::timeout(Duration::from_secs(2), ecoute.next())
        .await
        .expect("la première mise à jour n'est pas arrivée")
        .expect("flux d'écoute")
        .expect("notification");
    assert!(
        matches!(
            premiere,
            rmcp::model::ServerNotification::ResourceUpdatedNotification(_)
        ),
        "{premiere:?}"
    );
    ecoute.cancel().await.expect("annulation");
    *horloge.t.lock().unwrap() += 30;
    *disque.courant.lock().unwrap() = Mesure {
        libres: 140 * GIO,
        total: 1_862 * GIO,
    };
    demon.tour().await;
    let suite = tokio::time::timeout(Duration::from_millis(400), ecoute.next()).await;
    assert!(
        suite.is_err() || matches!(suite, Ok(Ok(None))),
        "l'écoute annulée a encore reçu : {suite:?}"
    );
    handle.abort();
    std::fs::remove_dir_all(&d).ok();
}
