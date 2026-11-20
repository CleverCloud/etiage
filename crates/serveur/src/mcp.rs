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
    ServerCapabilities, ServerConfig, ServerNotification, SubscribeRequestParams, Tool,
    UnsubscribeRequestParams,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{Peer, RoleServer};

use super::demon::Demon;

pub const URI_ETAT: &str = "etiage://etat";

/// Outils exposés aux agents.
pub struct ServeurMcp {
    demon: Arc<Demon>,
    /// Clients abonnés à la ressource etiage://etat.
    abonnes: Arc<Mutex<Vec<Peer<RoleServer>>>>,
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
            "etat": self.demon.etat(),
            "plus_gros": plus_gros,
            // null tant qu'aucun inventaire n'a jamais été mesuré (pris_a == 0)
            "age_inventaire_s": (inv.pris_a > 0).then(|| maintenant.saturating_sub(inv.pris_a)),
        })
    }

    fn historique_agrege(&self, heures: u32) -> serde_json::Value {
        let heures = heures.clamp(1, 720);
        let maintenant = self.demon.maintenant();
        let depuis = maintenant.saturating_sub(heures as u64 * 3_600);
        let echantillons = self.demon.historique(depuis);
        // Au plus 200 points {instant, libres_min} par tranches égales.
        let n = echantillons.len();
        let points: Vec<serde_json::Value> = if n <= 200 {
            echantillons
                .iter()
                .map(|e| serde_json::json!({ "instant": e.instant, "libres_min": e.libres }))
                .collect()
        } else {
            let taille = n.div_ceil(200);
            echantillons
                .chunks(taille)
                .map(|tranche| {
                    let min = tranche.iter().map(|e| e.libres).min().unwrap_or(0);
                    let dernier = tranche.last().unwrap();
                    serde_json::json!({ "instant": dernier.instant, "libres_min": min })
                })
                .collect()
        };
        serde_json::json!({ "depuis_s": depuis, "points": points })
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

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let vide = schema_objet(serde_json::json!({}), &[]);
        let recuperable = schema_objet(
            serde_json::json!({ "relancer": { "type": "boolean", "default": false } }),
            &[],
        );
        let historique = schema_objet(
            serde_json::json!({ "heures": { "type": "integer", "default": 24, "maximum": 720 } }),
            &[],
        );
        Ok(ListToolsResult {
            tools: vec![
                Tool::new(
                    "disque_etat",
                    "Niveau d'alerte disque, espace libre, vitesses de remplissage, temps restant avant saturation, et les trois plus gros postes récupérables connus.",
                    vide,
                ),
                Tool::new(
                    "disque_recuperable",
                    "Inventaire en lecture seule. Les tailles sont des bornes hautes. etiage ne supprime rien : un élément `sans_obstacle_connu` n'est pas une autorisation de suppression. `relancer: true` déclenche au plus un rafraîchissement par quart d'heure.",
                    recuperable,
                ),
                Tool::new(
                    "disque_historique",
                    "Échantillons agrégés de l'historique (au plus 200 points) sur `heures` (défaut 24, max 720).",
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
        if request.uri == URI_ETAT {
            self.abonnes.lock().unwrap().push(context.peer.clone());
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
        _request: UnsubscribeRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        Ok(())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let resultat = match request.name.as_ref() {
            "disque_etat" => {
                CallToolResult::success(vec![ContentBlock::json(self.contenu_etat())?])
            }
            "disque_recuperable" => {
                let relancer = request
                    .arguments
                    .as_ref()
                    .and_then(|a| a.get("relancer"))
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
                    "inventaire": inv,
                }))?])
            }
            "disque_historique" => {
                let heures = request
                    .arguments
                    .as_ref()
                    .and_then(|a| a.get("heures"))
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
        let mut ressource = Resource::new(URI_ETAT, "etat");
        ressource.description = Some(
            "État courant du disque surveillé par étiage (niveau, libre, temps restant, plus gros postes).".into(),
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
        if request.uri == URI_ETAT {
            Ok(ReadResourceResult::new(vec![ResourceContents::text(
                self.contenu_etat().to_string(),
                URI_ETAT,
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

    // Notifications de la ressource etiage://etat aux clients abonnés.
    let mut rx = demon.abonne_evenements();
    let abonnes = serveur.abonnes.clone();
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            if matches!(ev, Evenement::Montee { .. } | Evenement::Descente { .. }) {
                let notification = ServerNotification::ResourceUpdatedNotification(
                    ResourceUpdatedNotification::new(ResourceUpdatedNotificationParam::new(
                        URI_ETAT,
                    )),
                );
                let tous: Vec<Peer<RoleServer>> = abonnes.lock().unwrap().clone();
                for peer in tous {
                    let _ = peer.send_notification(notification.clone()).await;
                }
            }
        }
    });

    let config = StreamableHttpServerConfig::default()
        .with_json_response(true)
        .with_sse_keep_alive(None);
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
