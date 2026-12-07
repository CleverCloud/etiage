//! Serveur MCP d'étiage, en HTTP streamable sur `127.0.0.1:port_mcp`, chemin `/mcp`.
//!
//! Contrat fixé par le plan de construction ; l'API du SDK `rmcp` 3.11 est
//! celle lue dans sa documentation et ses tests.

use std::sync::{Arc, Mutex};

use etiage_coeur::{Action, Demandeur, Element, Evenement, GIO};
use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestMethod, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    ErrorData, ListResourcesResult, ListToolsResult, PaginatedRequestParams,
    ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, ResourceUpdatedNotification, ResourceUpdatedNotificationParam,
    ServerCapabilities, ServerConfig, ServerNotification, SubscribeRequestParams,
    SubscriptionFilter, Tool, UnsubscribeRequestParams,
};
use rmcp::service::{RequestContext, SubscriptionContext};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{Peer, RoleServer};

use super::demon::Demon;

pub const URI_STATE: &str = "etiage://state";

/// Outils exposés aux agents.
/// Un client abonné via `resources/subscribe` (protocole d'avant 2026-07-28).
/// La clé est l'adresse de l'Arc d'initialisation : toutes les requêtes
/// d'une même session la partagent, `Peer` n'est pas `Eq`.
struct Abonne {
    cle: usize,
    peer: Peer<RoleServer>,
}

impl Clone for Abonne {
    fn clone(&self) -> Self {
        Self {
            cle: self.cle,
            peer: self.peer.clone(),
        }
    }
}

fn cle_session(peer: &Peer<RoleServer>) -> Option<usize> {
    peer.peer_info().map(|info| Arc::as_ptr(&info) as usize)
}

pub struct ServeurMcp {
    demon: Arc<Demon>,
    /// Clients abonnés à la ressource etiage://state (protocole ancien).
    abonnes: Arc<Mutex<Vec<Abonne>>>,
}

impl Clone for ServeurMcp {
    fn clone(&self) -> Self {
        Self {
            demon: self.demon.clone(),
            abonnes: self.abonnes.clone(),
        }
    }
}

fn schema_objet(properties: serde_json::Value, required: &[&str]) -> Arc<rmcp::model::JsonObject> {
    let mut m = serde_json::Map::new();
    m.insert("type".into(), "object".into());
    m.insert("properties".into(), properties);
    if !required.is_empty() {
        m.insert(
            "required".into(),
            required
                .iter()
                .map(|r| serde_json::Value::from(*r))
                .collect(),
        );
    }
    Arc::new(m)
}

impl ServeurMcp {
    fn contenu_etat(&self) -> serde_json::Value {
        let inv = self.demon.inventaire();
        let maintenant = self.demon.maintenant();
        let plus_gros: Vec<&Element> = inv.elements.iter().take(3).collect();
        serde_json::json!({
            "state": self.demon.etat(),
            "top_items": plus_gros,
            // null tant qu'aucun inventaire n'a jamais été mesuré (pris_a == 0)
            "inventory_age_s": (inv.pris_a > 0).then(|| maintenant.saturating_sub(inv.pris_a)),
        })
    }

    fn historique_agrege(&self, heures: u32) -> serde_json::Value {
        let heures = heures.clamp(1, 720);
        let maintenant = self.demon.maintenant();
        let depuis = maintenant.saturating_sub(heures as u64 * 3_600);
        let echantillons = self.demon.historique(depuis);
        // Au plus 200 points {instant, min_free} par tranches égales.
        let n = echantillons.len();
        let points: Vec<serde_json::Value> = if n <= 200 {
            echantillons
                .iter()
                .map(|e| serde_json::json!({ "instant": e.instant, "min_free": e.libres }))
                .collect()
        } else {
            let taille = n.div_ceil(200);
            echantillons
                .chunks(taille)
                .map(|tranche| {
                    let min = tranche.iter().map(|e| e.libres).min().unwrap_or(0);
                    let dernier = tranche.last().unwrap();
                    serde_json::json!({ "instant": dernier.instant, "min_free": min })
                })
                .collect()
        };
        serde_json::json!({ "since_s": depuis, "points": points })
    }
}

impl ServerHandler for ServeurMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_resources_subscribe()
                .build(),
        )
    }

    fn accepted_subscription_filter(
        &self,
        requested: &SubscriptionFilter,
    ) -> Option<SubscriptionFilter> {
        // Seule etiage://state est poussée. `None` laisserait
        // `subscriptions/listen` sans méthode pour le protocole 2026-07-28.
        let mut accepted = requested.supported_by(&self.get_info().capabilities);
        if let Some(uris) = accepted.resource_subscriptions.as_mut() {
            uris.retain(|uri| uri == URI_STATE);
        }
        if accepted
            .resource_subscriptions
            .as_ref()
            .is_some_and(|uris| uris.is_empty())
        {
            accepted.resource_subscriptions = None;
        }
        accepted
            .resource_subscriptions
            .is_some()
            .then_some(accepted)
    }

    async fn listen(&self, context: SubscriptionContext) -> Result<(), ErrorData> {
        // L'accusé est déjà parti. On s'abonne au canal avant le premier
        // await : le client ne reprend la main qu'après, le premier
        // événement ne se perd pas.
        let mut rx = self.demon.abonne_evenements();
        loop {
            tokio::select! {
                _ = context.cancelled() => return Ok(()),
                ev = rx.recv() => {
                    match ev {
                        Ok(Evenement::Montee { .. } | Evenement::Descente { .. }) => {
                            if context.sink().notify_resource_updated(URI_STATE).await.is_err() {
                                return Ok(());
                            }
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
                    }
                }
            }
        }
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let vide = schema_objet(serde_json::json!({}), &[]);
        let recuperable = schema_objet(
            serde_json::json!({ "refresh": { "type": "boolean", "default": false } }),
            &[],
        );
        let historique = schema_objet(
            serde_json::json!({ "hours": { "type": "integer", "default": 24, "maximum": 720 } }),
            &[],
        );
        Ok(ListToolsResult {
            tools: vec![
                Tool::new(
                    "disk_state",
                    "Disk alert level, free space, fill rates, time until full, and the largest known recoverable items.",
                    vide,
                ),
                Tool::new(
                    "disk_recoverable",
                    "Read-only inventory of recoverable space. Sizes are upper bounds. etiage never deletes anything: a `sans_obstacle_connu` item is not permission to delete. `refresh: true` triggers at most one refresh every 15 minutes.",
                    recuperable,
                ),
                Tool::new(
                    "disk_history",
                    "Aggregated history samples (at most 200 points) over `hours` (default 24, max 720).",
                    historique,
                ),
            ],
            ..Default::default()
        })
    }

    #[allow(deprecated)]
    async fn subscribe(
        &self,
        request: SubscribeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        if request.uri == URI_STATE {
            if let Some(cle) = cle_session(&context.peer) {
                let mut abonnes = self.abonnes.lock().unwrap();
                if !abonnes.iter().any(|a| a.cle == cle) {
                    abonnes.push(Abonne {
                        cle,
                        peer: context.peer.clone(),
                    });
                }
            }
            Ok(())
        } else {
            Err(ErrorData::resource_not_found(
                format!("ressource inconnue : {}", request.uri),
                None,
            ))
        }
    }

    #[allow(deprecated)]
    async fn unsubscribe(
        &self,
        request: UnsubscribeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        if request.uri != URI_STATE {
            return Err(ErrorData::resource_not_found(
                format!("ressource inconnue : {}", request.uri),
                None,
            ));
        }
        if let Some(cle) = cle_session(&context.peer) {
            self.abonnes.lock().unwrap().retain(|a| a.cle != cle);
        }
        Ok(())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let resultat = match request.name.as_ref() {
            "disk_state" => CallToolResult::success(vec![ContentBlock::json(self.contenu_etat())?]),
            "disk_recoverable" => {
                let relancer = request
                    .arguments
                    .as_ref()
                    .and_then(|a| a.get("refresh"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let action = if relancer {
                    self.demon.demander_inventaire(Demandeur::Agent).await
                } else {
                    Action::Rien
                };
                let inv = self.demon.inventaire();
                CallToolResult::success(vec![ContentBlock::json(serde_json::json!({
                    "action": action,
                    "inventory": inv,
                }))?])
            }
            "disk_history" => {
                let heures = request
                    .arguments
                    .as_ref()
                    .and_then(|a| a.get("hours"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(24) as u32;
                CallToolResult::success(vec![ContentBlock::json(self.historique_agrege(heures))?])
            }
            _ => return Err(ErrorData::method_not_found::<CallToolRequestMethod>()),
        };
        Ok(resultat.into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let mut ressource = Resource::new(URI_STATE, "state");
        ressource.description = Some(
            "Current disk state watched by etiage (level, free space, time until full, largest items).".into(),
        );
        ressource.mime_type = Some("application/json".into());
        Ok(ListResourcesResult {
            resources: vec![ressource],
            ..Default::default()
        })
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if request.uri == URI_STATE {
            Ok(ReadResourceResult::new(vec![ResourceContents::text(
                self.contenu_etat().to_string(),
                URI_STATE,
            )])
            .into())
        } else {
            Err(ErrorData::resource_not_found(
                format!("ressource inconnue : {}", request.uri),
                None,
            ))
        }
    }
}

/// Sert le MCP sur `127.0.0.1:port`, chemin `/mcp`, et pousse une notification
/// `resources/updated` aux clients à chaque montée ou descente de niveau.
pub async fn servir_mcp(demon: Arc<Demon>, port: u16) -> anyhow::Result<()> {
    let serveur = ServeurMcp {
        demon: demon.clone(),
        abonnes: Arc::new(Mutex::new(Vec::new())),
    };

    // Notifications de la ressource etiage://state aux clients abonnés.
    let mut rx = demon.abonne_evenements();
    let abonnes = serveur.abonnes.clone();
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            if matches!(ev, Evenement::Montee { .. } | Evenement::Descente { .. }) {
                let notification = ServerNotification::ResourceUpdatedNotification(
                    ResourceUpdatedNotification::new(ResourceUpdatedNotificationParam::new(
                        URI_STATE,
                    )),
                );
                let tous: Vec<Abonne> = {
                    let mut gardes = abonnes.lock().unwrap();
                    gardes.retain(|a| !a.peer.is_transport_closed());
                    gardes.clone()
                };
                let mut morts = Vec::new();
                for abonne in tous {
                    if abonne
                        .peer
                        .send_notification(notification.clone())
                        .await
                        .is_err()
                    {
                        morts.push(abonne.cle);
                    }
                }
                if !morts.is_empty() {
                    abonnes.lock().unwrap().retain(|a| !morts.contains(&a.cle));
                }
            }
        }
    });

    let config = StreamableHttpServerConfig::default()
        .with_json_response(true)
        .with_sse_keep_alive(None)
        // Hôte épinglé avec son port (anti DNS-rebinding) et tout en-tête
        // Origin refusé : seuls les clients MCP locaux (sans Origin) passent.
        .with_allowed_hosts([format!("127.0.0.1:{port}"), format!("localhost:{port}")])
        .enforce_origin_validation();
    let service: StreamableHttpService<ServeurMcp, LocalSessionManager> =
        StreamableHttpService::new(move || Ok(serveur.clone()), Default::default(), config);
    let router = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    tracing::info!("étiage MCP écoute sur 127.0.0.1:{port}/mcp");
    axum::serve(listener, router).await?;
    Ok(())
}

/// Taille en Gio d'un nombre d'octets, pour les tests.
#[allow(dead_code)]
pub fn gio(octets: u64) -> u64 {
    octets / GIO
}
