//! etiage MCP server, streamable HTTP on `127.0.0.1:port_mcp`, path `/mcp`.
//!
//! The contract comes from the construction plan. The `rmcp` 3 API is the
//! one read from its documentation and its tests.

use std::sync::{Arc, Mutex};

use etiage_coeur::{Action, Element, Event, GIB, Requester};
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

use super::daemon::Daemon;

pub const URI_STATE: &str = "etiage://state";

/// Tools exposed to agents.
/// A client subscribed via `resources/subscribe` (protocol from before
/// 2026-07-28). The key is the address of the initialization Arc: every
/// request of one session shares it, and `Peer` is not `Eq`.
struct Subscriber {
    key: usize,
    peer: Peer<RoleServer>,
}

impl Clone for Subscriber {
    fn clone(&self) -> Self {
        Self {
            key: self.key,
            peer: self.peer.clone(),
        }
    }
}

fn session_key(peer: &Peer<RoleServer>) -> Option<usize> {
    peer.peer_info().map(|info| Arc::as_ptr(&info) as usize)
}

pub struct McpServer {
    daemon: Arc<Daemon>,
    /// Clients subscribed to etiage://state (legacy protocol).
    subscribers: Arc<Mutex<Vec<Subscriber>>>,
}

impl Clone for McpServer {
    fn clone(&self) -> Self {
        Self {
            daemon: self.daemon.clone(),
            subscribers: self.subscribers.clone(),
        }
    }
}

fn object_schema(properties: serde_json::Value, required: &[&str]) -> Arc<rmcp::model::JsonObject> {
    let mut map = serde_json::Map::new();
    map.insert("type".into(), "object".into());
    map.insert("properties".into(), properties);
    if !required.is_empty() {
        map.insert(
            "required".into(),
            required
                .iter()
                .map(|name| serde_json::Value::from(*name))
                .collect(),
        );
    }
    Arc::new(map)
}

impl McpServer {
    fn state_contents(&self) -> serde_json::Value {
        let inventory = self.daemon.inventory();
        let now = self.daemon.now();
        let top: Vec<&Element> = inventory.elements.iter().take(3).collect();
        serde_json::json!({
            "state": self.daemon.state(),
            "top_items": top,
            // null until an inventory has actually been measured (taken_at == 0)
            "inventory_age_s": (inventory.taken_at > 0).then(|| now.saturating_sub(inventory.taken_at)),
        })
    }

    fn aggregated_history(&self, hours: u32) -> serde_json::Value {
        let hours = hours.clamp(1, 720);
        let now = self.daemon.now();
        let since = now.saturating_sub(hours as u64 * 3_600);
        let samples = self.daemon.history(since);
        // At most 200 points {instant, min_free}, in equal slices.
        let n = samples.len();
        let points: Vec<serde_json::Value> = if n <= 200 {
            samples
                .iter()
                .map(|sample| serde_json::json!({ "instant": sample.instant, "min_free": sample.free }))
                .collect()
        } else {
            let size = n.div_ceil(200);
            samples
                .chunks(size)
                .map(|slice| {
                    let min = slice.iter().map(|sample| sample.free).min().unwrap_or(0);
                    let last = slice.last().unwrap();
                    serde_json::json!({ "instant": last.instant, "min_free": min })
                })
                .collect()
        };
        serde_json::json!({ "since_s": since, "points": points })
    }
}

impl ServerHandler for McpServer {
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
        // Only etiage://state is pushed. `None` would leave
        // `subscriptions/listen` without a method for protocol 2026-07-28.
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
        // The acknowledgement has already been sent. Subscribe to the
        // channel before the first await: the client only resumes after
        // that, so the first event is not lost.
        let mut rx = self.daemon.subscribe_events();
        loop {
            tokio::select! {
                _ = context.cancelled() => return Ok(()),
                event = rx.recv() => {
                    match event {
                        Ok(Event::Rise { .. } | Event::Fall { .. }) => {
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
        let empty = object_schema(serde_json::json!({}), &[]);
        let recoverable = object_schema(
            serde_json::json!({ "refresh": { "type": "boolean", "default": false } }),
            &[],
        );
        let history = object_schema(
            serde_json::json!({ "hours": { "type": "integer", "default": 24, "maximum": 720 } }),
            &[],
        );
        Ok(ListToolsResult {
            tools: vec![
                Tool::new(
                    "disk_state",
                    "Disk alert level, free space, fill rates, time until full, and the largest known recoverable items.",
                    empty,
                ),
                Tool::new(
                    "disk_recoverable",
                    "Read-only inventory of recoverable space. Sizes are upper bounds. etiage never deletes anything: a `SansObstacleConnu` item is not permission to delete. `refresh: true` triggers at most one refresh every 15 minutes.",
                    recoverable,
                ),
                Tool::new(
                    "disk_history",
                    "Aggregated history samples (at most 200 points) over `hours` (default 24, max 720).",
                    history,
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
            if let Some(key) = session_key(&context.peer) {
                let mut subscribers = self.subscribers.lock().unwrap();
                if !subscribers.iter().any(|subscriber| subscriber.key == key) {
                    subscribers.push(Subscriber {
                        key,
                        peer: context.peer.clone(),
                    });
                }
            }
            Ok(())
        } else {
            Err(ErrorData::resource_not_found(
                format!("unknown resource: {}", request.uri),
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
                format!("unknown resource: {}", request.uri),
                None,
            ));
        }
        if let Some(key) = session_key(&context.peer) {
            self.subscribers
                .lock()
                .unwrap()
                .retain(|subscriber| subscriber.key != key);
        }
        Ok(())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let result = match request.name.as_ref() {
            "disk_state" => {
                CallToolResult::success(vec![ContentBlock::json(self.state_contents())?])
            }
            "disk_recoverable" => {
                let refresh = request
                    .arguments
                    .as_ref()
                    .and_then(|args| args.get("refresh"))
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false);
                let action = if refresh {
                    self.daemon.request_inventory(Requester::Agent).await
                } else {
                    Action::Nothing
                };
                let inventory = self.daemon.inventory();
                CallToolResult::success(vec![ContentBlock::json(serde_json::json!({
                    "action": action,
                    "inventory": inventory,
                }))?])
            }
            "disk_history" => {
                let hours = request
                    .arguments
                    .as_ref()
                    .and_then(|args| args.get("hours"))
                    .and_then(|value| value.as_u64())
                    .unwrap_or(24) as u32;
                CallToolResult::success(vec![ContentBlock::json(self.aggregated_history(hours))?])
            }
            _ => return Err(ErrorData::method_not_found::<CallToolRequestMethod>()),
        };
        Ok(result.into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let mut resource = Resource::new(URI_STATE, "state");
        resource.description = Some(
            "Current disk state watched by etiage (level, free space, time until full, largest items).".into(),
        );
        resource.mime_type = Some("application/json".into());
        Ok(ListResourcesResult {
            resources: vec![resource],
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
                self.state_contents().to_string(),
                URI_STATE,
            )])
            .into())
        } else {
            Err(ErrorData::resource_not_found(
                format!("unknown resource: {}", request.uri),
                None,
            ))
        }
    }
}

/// Serves MCP on `127.0.0.1:port`, path `/mcp`, and pushes a
/// `resources/updated` notification to clients on every rise or fall.
pub async fn serve_mcp(daemon: Arc<Daemon>, port: u16) -> anyhow::Result<()> {
    let server = McpServer {
        daemon: daemon.clone(),
        subscribers: Arc::new(Mutex::new(Vec::new())),
    };

    // Notifications of etiage://state to subscribed clients.
    let mut rx = daemon.subscribe_events();
    let subscribers = server.subscribers.clone();
    tokio::spawn(async move {
        while let Ok(event) = rx.recv().await {
            if matches!(event, Event::Rise { .. } | Event::Fall { .. }) {
                let notification = ServerNotification::ResourceUpdatedNotification(
                    ResourceUpdatedNotification::new(ResourceUpdatedNotificationParam::new(
                        URI_STATE,
                    )),
                );
                let live: Vec<Subscriber> = {
                    let mut kept = subscribers.lock().unwrap();
                    kept.retain(|subscriber| !subscriber.peer.is_transport_closed());
                    kept.clone()
                };
                let mut dead = Vec::new();
                for subscriber in live {
                    if subscriber
                        .peer
                        .send_notification(notification.clone())
                        .await
                        .is_err()
                    {
                        dead.push(subscriber.key);
                    }
                }
                if !dead.is_empty() {
                    subscribers
                        .lock()
                        .unwrap()
                        .retain(|subscriber| !dead.contains(&subscriber.key));
                }
            }
        }
    });

    let config = StreamableHttpServerConfig::default()
        .with_json_response(true)
        .with_sse_keep_alive(None)
        // Host pinned with its port (DNS-rebinding defense) and every
        // Origin header refused: only local MCP clients (no Origin) pass.
        .with_allowed_hosts([format!("127.0.0.1:{port}"), format!("localhost:{port}")])
        .enforce_origin_validation();
    let service: StreamableHttpService<McpServer, LocalSessionManager> =
        StreamableHttpService::new(move || Ok(server.clone()), Default::default(), config);
    let router = axum::Router::new().nest_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    tracing::info!("etiage MCP listening on 127.0.0.1:{port}/mcp");
    axum::serve(listener, router).await?;
    Ok(())
}

/// Size in GiB of a byte count, for tests.
#[allow(dead_code)]
pub fn gib(bytes: u64) -> u64 {
    bytes / GIB
}
