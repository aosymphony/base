//! Self-service REST endpoints for api-server.
//!
//! Two route groups with different auth scopes:
//!
//! | Path                                    | Auth        | Audience           |
//! |-----------------------------------------|-------------|--------------------|
//! | `/api/v1/<product>/self-service/...`    | JWT         | Internal users     |
//! | `/api/v1/partner/self-service/...`      | PartnerToken| External partners  |
//!
//! Both groups share the same catalog data model and handlers; the
//! difference is the role scope available to the caller.
//!
//! ## Internal endpoints (JWT-scoped)
//!
//! | Method  | Path                                               |
//! |---------|----------------------------------------------------|
//! | GET     | `/api/v1/<product>/self-service/items`             |
//! | GET     | `/api/v1/<product>/self-service/items/:id`         |
//! | POST    | `/api/v1/<product>/self-service/items/:id/submit`  |
//! | GET     | `/api/v1/<product>/self-service/requests/:id`      |
//! | POST    | `/api/v1/<product>/self-service/requests/:id/approve` |
//! | POST    | `/api/v1/<product>/self-service/requests/:id/reject`  |
//! | GET     | `/api/v1/<product>/self-service/requests`          |
//!
//! ## Partner endpoints (PartnerToken-scoped)
//!
//! | Method  | Path                                               |
//! |---------|----------------------------------------------------|
//! | GET     | `/api/v1/partner/self-service/items`               |
//! | GET     | `/api/v1/partner/self-service/items/:id`           |
//! | POST    | `/api/v1/partner/self-service/items/:id/submit`    |
//! | GET     | `/api/v1/partner/self-service/requests/:id`        |
//! | GET     | `/api/v1/partner/self-service/requests`            |
//!
//! Partners CANNOT approve or reject — only admins can via the internal
//! endpoints.
//!
//! ## Wiring
//!
//! Integration into api-server is a one-line call to
//! `self_service::build_router(app_state)` per product, plus
//! `self_service::build_partner_router(app_state)` once.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::{
    BackingMode, Catalog, CatalogItem, Execution, ExecutionBackend, Product, Requester,
    SelfServiceRole, SubmittedRequest,
};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// ═══════════════════════════════════════════════════════════════════
// RequestSink — persistence trait
// ═══════════════════════════════════════════════════════════════════
//
// The REST handlers persist submitted requests through this trait
// rather than a concrete map, so production wires in an
// `request-store` backed by a real KV store (RocksDB in Embedded,
// TiKV in Service) while tests continue to use the built-in
// `InMemoryRequestSink`.

use async_trait::async_trait;

#[async_trait]
pub trait RequestSink: Send + Sync {
    async fn insert(&self, req: &SubmittedRequest) -> Result<(), String>;
    async fn get(&self, id: Uuid) -> Result<Option<SubmittedRequest>, String>;
    async fn list(&self) -> Result<Vec<SubmittedRequest>, String>;
    /// Apply a mutation under a take-then-put semantics so callers
    /// can transition state atomically from their perspective.
    async fn update(&self, req: &SubmittedRequest) -> Result<(), String>;
}

/// Simple in-memory backing. Not durable; fine for tests and
/// single-process development.
#[derive(Clone, Default)]
pub struct InMemoryRequestSink {
    inner: Arc<Mutex<BTreeMap<Uuid, SubmittedRequest>>>,
}

impl InMemoryRequestSink {
    pub fn new() -> Self {
        Self { inner: Arc::new(Mutex::new(BTreeMap::new())) }
    }
}

#[async_trait]
impl RequestSink for InMemoryRequestSink {
    async fn insert(&self, req: &SubmittedRequest) -> Result<(), String> {
        self.inner.lock().unwrap().insert(req.id, req.clone());
        Ok(())
    }
    async fn get(&self, id: Uuid) -> Result<Option<SubmittedRequest>, String> {
        Ok(self.inner.lock().unwrap().get(&id).cloned())
    }
    async fn list(&self) -> Result<Vec<SubmittedRequest>, String> {
        Ok(self.inner.lock().unwrap().values().cloned().collect())
    }
    async fn update(&self, req: &SubmittedRequest) -> Result<(), String> {
        self.inner.lock().unwrap().insert(req.id, req.clone());
        Ok(())
    }
}

// ═══════════════════════════════════════════════════════════════════
// WorkflowDispatcher — optional hook from catalog-submit to workflow execution
// ═══════════════════════════════════════════════════════════════════
//
// When a submitted request's catalog item has BackingMode::WgeWorkflow,
// the REST handler calls `dispatch()` on this trait to actually start
// the workflow. The trait is deliberately WGE-agnostic so the
// catalog crate does not depend on wge; production wires an adapter
// crate (wge-dispatcher) that implements this trait over wge-orc.
//
// Default behaviour: no dispatcher registered ⇒ submit just persists
// the request. The workflow will be picked up by an out-of-band
// reconciler or admin. This keeps the catalog useful even in
// deployments that do not embed the WGE runtime (e.g. MFT-only).

#[async_trait]
pub trait WorkflowDispatcher: Send + Sync {
    /// Start executing the backing workflow for a submitted request.
    /// Returns a backend-specific run identifier on success.
    async fn dispatch(
        &self,
        item: &CatalogItem,
        req: &SubmittedRequest,
    ) -> Result<DispatchOutcome, String>;
}

/// What the dispatcher tells the caller after accepting a request.
#[derive(Debug, Clone)]
pub struct DispatchOutcome {
    /// Backend-specific run identifier (WGE run UUID, etc.).
    pub run_id: String,
    /// Logical workflow reference (file path, blob hash, URN).
    pub workflow: String,
    /// Optional live-log pointer the API can surface to the caller.
    pub log_ref: Option<String>,
}

/// Default no-op dispatcher. Always returns an error without side
/// effects; used when a SelfServiceState is constructed without
/// explicit dispatcher wiring.
#[derive(Clone, Default)]
pub struct NoOpDispatcher;

#[async_trait]
impl WorkflowDispatcher for NoOpDispatcher {
    async fn dispatch(
        &self,
        _item: &CatalogItem,
        _req: &SubmittedRequest,
    ) -> Result<DispatchOutcome, String> {
        Err("no workflow dispatcher configured".into())
    }
}

// ═══════════════════════════════════════════════════════════════════
// Shared state
// ═══════════════════════════════════════════════════════════════════

/// Per-product catalog + request sink + optional workflow dispatcher.
#[derive(Clone)]
pub struct SelfServiceState {
    pub product: Product,
    pub catalog: Arc<Catalog>,
    /// Persistent request backing. Tests use `InMemoryRequestSink`;
    /// production wires an adapter over `request-store`.
    pub requests: Arc<dyn RequestSink>,
    /// Optional workflow dispatcher. When set and the catalog item
    /// has BackingMode::WgeWorkflow, submit dispatches the workflow
    /// and annotates the request's `execution` field with the run_id.
    pub dispatcher: Option<Arc<dyn WorkflowDispatcher>>,
}

impl SelfServiceState {
    /// Construct with an in-memory sink and no dispatcher. Convenience for tests.
    pub fn new(product: Product, catalog: Catalog) -> Self {
        Self {
            product,
            catalog: Arc::new(catalog),
            requests: Arc::new(InMemoryRequestSink::new()),
            dispatcher: None,
        }
    }

    /// Construct with a custom request sink (e.g. an adapter over
    /// `request-store` in production).
    pub fn with_sink(product: Product, catalog: Catalog, sink: Arc<dyn RequestSink>) -> Self {
        Self {
            product,
            catalog: Arc::new(catalog),
            requests: sink,
            dispatcher: None,
        }
    }

    /// Construct with both a persistent sink and a workflow dispatcher.
    /// This is the production wiring.
    pub fn with_sink_and_dispatcher(
        product: Product,
        catalog: Catalog,
        sink: Arc<dyn RequestSink>,
        dispatcher: Arc<dyn WorkflowDispatcher>,
    ) -> Self {
        Self {
            product,
            catalog: Arc::new(catalog),
            requests: sink,
            dispatcher: Some(dispatcher),
        }
    }
}

// ═══════════════════════════════════════════════════════════════════
// Request payloads
// ═══════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Deserialize)]
pub struct SubmitPayload {
    #[serde(default)]
    pub inputs: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApprovalPayload {
    #[serde(default)]
    pub note: Option<String>,
}

// ═══════════════════════════════════════════════════════════════════
// Response payloads
// ═══════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemListResponse {
    pub product: String,
    pub total: usize,
    pub items: Vec<CatalogItemSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogItemSummary {
    pub id: String,
    pub title: String,
    pub role: String,
    pub require_approval: bool,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
    pub detail: Option<String>,
}

// ═══════════════════════════════════════════════════════════════════
// Router construction
// ═══════════════════════════════════════════════════════════════════

/// Build the internal (JWT-scoped) self-service sub-router for a product.
///
/// In the parent Router, mount this under
/// `/api/v1/<product.shortname()>/self-service` and layer JWT auth:
///
/// ```ignore
/// let ss = self_service::build_router(SelfServiceState::new(Product::AoMft, cat));
/// let app = app.nest("/api/v1/mft/self-service", ss.layer(jwt_middleware()));
/// ```
pub fn build_router(state: SelfServiceState) -> Router {
    Router::new()
        .route("/items",              get(list_items))
        .route("/items/:id",          get(describe_item))
        .route("/items/:id/submit",   post(submit_item))
        .route("/requests",           get(list_requests))
        .route("/requests/:id",       get(get_request))
        .route("/requests/:id/approve", post(approve_request))
        .route("/requests/:id/reject",  post(reject_request))
        .with_state(state)
}

/// Build the partner (PartnerToken-scoped) self-service router.
///
/// Partners can list/describe/submit items tagged with role=partner,
/// and read their own request status — but cannot approve or reject.
pub fn build_partner_router(state: SelfServiceState) -> Router {
    Router::new()
        .route("/items",              get(list_items_partner))
        .route("/items/:id",          get(describe_item_partner))
        .route("/items/:id/submit",   post(submit_item_partner))
        .route("/requests",           get(list_requests_partner))
        .route("/requests/:id",       get(get_request_partner))
        .with_state(state)
}

// ═══════════════════════════════════════════════════════════════════
// Internal (JWT) handlers
// ═══════════════════════════════════════════════════════════════════
//
// These handlers expect the caller role to have been set on the request
// by the JWT middleware. The demo extracts role from a convention
// header `X-AO-Role` for illustration; production wires it through
// axum::Extension<Claims>.

// ═══════════════════════════════════════════════════════════════════
// Auth claims (generic, JWT-independent)
// ═══════════════════════════════════════════════════════════════════
//
// Ao-catalog doesn't depend on any specific JWT implementation. Instead
// it defines two small request-extension types that middleware can
// populate. Handlers prefer the extension value if present; otherwise
// they fall back to the X-AO-* demo headers (still useful for tests
// and internal tools).

/// Authenticated internal caller's role + identity. Populated by
/// JWT middleware in api-server and inserted into request extensions.
#[derive(Debug, Clone)]
pub struct AuthClaims {
    pub user_id: String,
    pub role: SelfServiceRole,
}

/// Authenticated partner caller. Populated by partner-token middleware.
#[derive(Debug, Clone)]
pub struct PartnerAuthClaims {
    pub partner_id: String,
    #[allow(dead_code)]
    pub scopes: Vec<String>,
}

fn role_from_request(
    claims: Option<&AuthClaims>,
    headers: &axum::http::HeaderMap,
) -> SelfServiceRole {
    if let Some(c) = claims {
        return c.role;
    }
    role_from_header(headers)
}

fn user_from_request(
    claims: Option<&AuthClaims>,
    headers: &axum::http::HeaderMap,
) -> String {
    if let Some(c) = claims {
        return c.user_id.clone();
    }
    user_from_header(headers)
}

fn role_from_header(headers: &axum::http::HeaderMap) -> SelfServiceRole {
    headers.get("x-ao-role")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| match s.to_ascii_lowercase().as_str() {
            "partner"  => Some(SelfServiceRole::Partner),
            "business" => Some(SelfServiceRole::Business),
            "operator" => Some(SelfServiceRole::Operator),
            "admin"    => Some(SelfServiceRole::Admin),
            _ => None,
        })
        .unwrap_or(SelfServiceRole::Operator)
}

fn user_from_header(headers: &axum::http::HeaderMap) -> String {
    headers.get("x-ao-user-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("anonymous")
        .to_string()
}

async fn list_items(
    State(state): State<SelfServiceState>,
    claims: Option<axum::Extension<AuthClaims>>,
    headers: axum::http::HeaderMap,
) -> Json<ItemListResponse> {
    let role = role_from_request(claims.as_ref().map(|e| &e.0), &headers);
    let items: Vec<CatalogItemSummary> = state.catalog
        .list_for_role(role)
        .into_iter()
        .map(to_summary)
        .collect();
    Json(ItemListResponse {
        product: state.product.shortname().to_string(),
        total: items.len(),
        items,
    })
}

async fn describe_item(
    State(state): State<SelfServiceState>,
    Path(id): Path<String>,
    claims: Option<axum::Extension<AuthClaims>>,
    headers: axum::http::HeaderMap,
) -> Result<Json<CatalogItem>, (StatusCode, Json<ErrorBody>)> {
    let role = role_from_request(claims.as_ref().map(|e| &e.0), &headers);
    match state.catalog.get_for_role(&id, role) {
        Some(item) => Ok(Json(item.clone())),
        None => Err(not_found(&format!("catalog item {} not visible for role {:?}", id, role))),
    }
}

async fn submit_item(
    State(state): State<SelfServiceState>,
    Path(id): Path<String>,
    claims: Option<axum::Extension<AuthClaims>>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<SubmitPayload>,
) -> Result<(StatusCode, Json<SubmittedRequest>), (StatusCode, Json<ErrorBody>)> {
    let claims_ref = claims.as_ref().map(|e| &e.0);
    let role = role_from_request(claims_ref, &headers);
    let user = user_from_request(claims_ref, &headers);
    let item = state.catalog.get_for_role(&id, role)
        .ok_or_else(|| not_found(&format!("catalog item {} not visible for role {:?}", id, role)))?
        .clone();
    let mut req = SubmittedRequest::new(
        &item,
        Requester::User { id: user, role },
        payload.inputs,
    ).map_err(|e| bad_request(&e.to_string()))?;
    maybe_dispatch(&state, &item, &mut req).await;
    state.requests.insert(&req).await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR,
                      Json(ErrorBody { error: "persist_failed".into(), detail: Some(e) })))?;
    Ok((StatusCode::CREATED, Json(req)))
}

/// If the item has a WgeWorkflow backing and the state has a
/// dispatcher, invoke it and annotate `req.execution`. Dispatcher
/// errors are swallowed into a structured log entry but do not fail
/// the submit itself; the API caller gets the persisted record and
/// can retry via an admin channel.
async fn maybe_dispatch(
    state: &SelfServiceState,
    item: &CatalogItem,
    req: &mut SubmittedRequest,
) {
    let (workflow, _defaults) = match &item.backing {
        BackingMode::WgeWorkflow { path, defaults } => (path.clone(), defaults.clone()),
        _ => return,
    };
    let Some(disp) = state.dispatcher.as_ref() else {
        tracing::debug!(request_id = %req.id, "no dispatcher; skipping workflow dispatch");
        return;
    };
    match disp.dispatch(item, req).await {
        Ok(outcome) => {
            req.execution = Some(Execution {
                started_at: chrono::Utc::now(),
                finished_at: None,
                backend: ExecutionBackend::WgeRun {
                    run_id: outcome.run_id,
                    workflow: outcome.workflow,
                },
                log_ref: outcome.log_ref,
            });
        }
        Err(e) => {
            tracing::warn!(
                request_id = %req.id,
                workflow = %workflow,
                error = %e,
                "workflow dispatch failed — request persisted without execution record"
            );
        }
    }
}

async fn get_request(
    State(state): State<SelfServiceState>,
    Path(id): Path<String>,
) -> Result<Json<SubmittedRequest>, (StatusCode, Json<ErrorBody>)> {
    let uuid = Uuid::parse_str(&id).map_err(|e| bad_request(&e.to_string()))?;
    match state.requests.get(uuid).await {
        Ok(Some(r)) => Ok(Json(r)),
        Ok(None) => Err(not_found(&format!("request {} not found", id))),
        Err(e) => Err((StatusCode::INTERNAL_SERVER_ERROR,
                       Json(ErrorBody { error: "lookup_failed".into(), detail: Some(e) }))),
    }
}

async fn list_requests(
    State(state): State<SelfServiceState>,
) -> Result<Json<Vec<SubmittedRequest>>, (StatusCode, Json<ErrorBody>)> {
    state.requests.list().await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR,
                      Json(ErrorBody { error: "list_failed".into(), detail: Some(e) })))
}

async fn approve_request(
    State(state): State<SelfServiceState>,
    Path(id): Path<String>,
    claims: Option<axum::Extension<AuthClaims>>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<ApprovalPayload>,
) -> Result<Json<SubmittedRequest>, (StatusCode, Json<ErrorBody>)> {
    // Only admins can approve
    let claims_ref = claims.as_ref().map(|e| &e.0);
    let role = role_from_request(claims_ref, &headers);
    if role != SelfServiceRole::Admin {
        return Err((StatusCode::FORBIDDEN, Json(ErrorBody {
            error: "forbidden".into(),
            detail: Some("only admin role may approve".into()),
        })));
    }
    let approver = user_from_request(claims_ref, &headers);
    let uuid = Uuid::parse_str(&id).map_err(|e| bad_request(&e.to_string()))?;
    let mut req = match state.requests.get(uuid).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(not_found(&format!("request {} not found", id))),
        Err(e) => return Err((StatusCode::INTERNAL_SERVER_ERROR,
                              Json(ErrorBody { error: "lookup_failed".into(), detail: Some(e) }))),
    };
    req.approve(&approver, payload.note);
    state.requests.update(&req).await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR,
                      Json(ErrorBody { error: "persist_failed".into(), detail: Some(e) })))?;
    Ok(Json(req))
}

async fn reject_request(
    State(state): State<SelfServiceState>,
    Path(id): Path<String>,
    claims: Option<axum::Extension<AuthClaims>>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<ApprovalPayload>,
) -> Result<Json<SubmittedRequest>, (StatusCode, Json<ErrorBody>)> {
    let claims_ref = claims.as_ref().map(|e| &e.0);
    let role = role_from_request(claims_ref, &headers);
    if role != SelfServiceRole::Admin {
        return Err((StatusCode::FORBIDDEN, Json(ErrorBody {
            error: "forbidden".into(),
            detail: Some("only admin role may reject".into()),
        })));
    }
    let approver = user_from_request(claims_ref, &headers);
    let uuid = Uuid::parse_str(&id).map_err(|e| bad_request(&e.to_string()))?;
    let mut req = match state.requests.get(uuid).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(not_found(&format!("request {} not found", id))),
        Err(e) => return Err((StatusCode::INTERNAL_SERVER_ERROR,
                              Json(ErrorBody { error: "lookup_failed".into(), detail: Some(e) }))),
    };
    req.reject(&approver, payload.note);
    state.requests.update(&req).await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR,
                      Json(ErrorBody { error: "persist_failed".into(), detail: Some(e) })))?;
    Ok(Json(req))
}

// ═══════════════════════════════════════════════════════════════════
// Partner (PartnerToken) handlers
// ═══════════════════════════════════════════════════════════════════
//
// These handlers force role = Partner regardless of headers, so they
// can never see or interact with higher-scoped items.

fn partner_id_from_header(headers: &axum::http::HeaderMap) -> Result<String, (StatusCode, Json<ErrorBody>)> {
    headers.get("x-ao-partner-id")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| (StatusCode::UNAUTHORIZED, Json(ErrorBody {
            error: "unauthorized".into(),
            detail: Some("missing X-AO-Partner-ID (or partner token)".into()),
        })))
}

fn partner_id_from_request(
    claims: Option<&PartnerAuthClaims>,
    headers: &axum::http::HeaderMap,
) -> Result<String, (StatusCode, Json<ErrorBody>)> {
    if let Some(c) = claims {
        return Ok(c.partner_id.clone());
    }
    partner_id_from_header(headers)
}

async fn list_items_partner(
    State(state): State<SelfServiceState>,
) -> Json<ItemListResponse> {
    let items: Vec<CatalogItemSummary> = state.catalog
        .list_for_role(SelfServiceRole::Partner)
        .into_iter()
        .map(to_summary)
        .collect();
    Json(ItemListResponse {
        product: state.product.shortname().to_string(),
        total: items.len(),
        items,
    })
}

async fn describe_item_partner(
    State(state): State<SelfServiceState>,
    Path(id): Path<String>,
) -> Result<Json<CatalogItem>, (StatusCode, Json<ErrorBody>)> {
    match state.catalog.get_for_role(&id, SelfServiceRole::Partner) {
        Some(item) => Ok(Json(item.clone())),
        None => Err(not_found(&format!("catalog item {} not visible for partners", id))),
    }
}

async fn submit_item_partner(
    State(state): State<SelfServiceState>,
    Path(id): Path<String>,
    claims: Option<axum::Extension<PartnerAuthClaims>>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<SubmitPayload>,
) -> Result<(StatusCode, Json<SubmittedRequest>), (StatusCode, Json<ErrorBody>)> {
    let partner_id = partner_id_from_request(claims.as_ref().map(|e| &e.0), &headers)?;
    let item = state.catalog.get_for_role(&id, SelfServiceRole::Partner)
        .ok_or_else(|| not_found(&format!("catalog item {} not visible for partners", id)))?
        .clone();
    let mut req = SubmittedRequest::new(
        &item,
        Requester::Partner { partner_id },
        payload.inputs,
    ).map_err(|e| bad_request(&e.to_string()))?;
    maybe_dispatch(&state, &item, &mut req).await;
    state.requests.insert(&req).await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR,
                      Json(ErrorBody { error: "persist_failed".into(), detail: Some(e) })))?;
    Ok((StatusCode::CREATED, Json(req)))
}

async fn get_request_partner(
    State(state): State<SelfServiceState>,
    Path(id): Path<String>,
    claims: Option<axum::Extension<PartnerAuthClaims>>,
    headers: axum::http::HeaderMap,
) -> Result<Json<SubmittedRequest>, (StatusCode, Json<ErrorBody>)> {
    let partner_id = partner_id_from_request(claims.as_ref().map(|e| &e.0), &headers)?;
    let uuid = Uuid::parse_str(&id).map_err(|e| bad_request(&e.to_string()))?;
    let req = match state.requests.get(uuid).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(not_found(&format!("request {} not found", id))),
        Err(e) => return Err((StatusCode::INTERNAL_SERVER_ERROR,
                              Json(ErrorBody { error: "lookup_failed".into(), detail: Some(e) }))),
    };
    // Partners can only see their own requests
    match &req.requester {
        Requester::Partner { partner_id: p } if p == &partner_id => Ok(Json(req)),
        _ => Err(not_found(&format!("request {} not found", id))),
    }
}

async fn list_requests_partner(
    State(state): State<SelfServiceState>,
    claims: Option<axum::Extension<PartnerAuthClaims>>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Vec<SubmittedRequest>>, (StatusCode, Json<ErrorBody>)> {
    let partner_id = partner_id_from_request(claims.as_ref().map(|e| &e.0), &headers)?;
    let all = state.requests.list().await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR,
                      Json(ErrorBody { error: "list_failed".into(), detail: Some(e) })))?;
    let reqs: Vec<SubmittedRequest> = all.into_iter()
        .filter(|r| matches!(&r.requester, Requester::Partner { partner_id: p } if p == &partner_id))
        .collect();
    Ok(Json(reqs))
}

// ═══════════════════════════════════════════════════════════════════
// Helpers
// ═══════════════════════════════════════════════════════════════════

fn to_summary(item: &CatalogItem) -> CatalogItemSummary {
    CatalogItemSummary {
        id: item.id.clone(),
        title: item.title.clone(),
        role: format!("{:?}", item.role).to_lowercase(),
        require_approval: item.require_approval,
        tags: item.tags.clone(),
    }
}

fn not_found(msg: &str) -> (StatusCode, Json<ErrorBody>) {
    (StatusCode::NOT_FOUND, Json(ErrorBody {
        error: "not_found".into(),
        detail: Some(msg.to_string()),
    }))
}

fn bad_request(msg: &str) -> (StatusCode, Json<ErrorBody>) {
    (StatusCode::BAD_REQUEST, Json(ErrorBody {
        error: "bad_request".into(),
        detail: Some(msg.to_string()),
    }))
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BackingMode, CatalogParameter, ParameterKind, RequestState};
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn sample_state() -> SelfServiceState {
        let mut cat = Catalog::new();
        cat.register(CatalogItem {
            id: "mft.request-transfer".into(),
            title: "Request a one-off MFT transfer".into(),
            description: "desc".into(),
            product: Product::AoMft,
            role: SelfServiceRole::Operator,
            require_approval: false,
            backing: BackingMode::WgeWorkflow {
                path: "workflows/mft/request-transfer.yaml".into(),
                defaults: Default::default(),
            },
            parameters: vec![
                CatalogParameter {
                    name: "partner_id".into(),
                    label: "Partner ID".into(),
                    kind: ParameterKind::PartnerId,
                    required: true,
                    default: None,
                    description: None,
                    options: vec![],
                },
            ],
            tags: vec!["mft".into()],
            sla_hint: None,
        }).unwrap();
        cat.register(CatalogItem {
            id: "mft.partner-onboard-self".into(),
            title: "Partner onboard".into(),
            description: "desc".into(),
            product: Product::AoMft,
            role: SelfServiceRole::Partner,
            require_approval: true,
            backing: BackingMode::WgeWorkflow {
                path: "workflows/mft/partner-onboard.yaml".into(),
                defaults: Default::default(),
            },
            parameters: vec![],
            tags: vec!["mft".into(), "partner".into()],
            sla_hint: None,
        }).unwrap();
        SelfServiceState::new(Product::AoMft, cat)
    }

    #[tokio::test]
    async fn internal_list_sees_operator_items() {
        let state = sample_state();
        let app = build_router(state);
        let response = app
            .oneshot(Request::builder()
                .uri("/items")
                .header("x-ao-role", "operator")
                .body(Body::empty()).unwrap())
            .await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: ItemListResponse = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body.product, "mft");
        assert_eq!(body.total, 2);   // operator sees both partner + operator items
    }

    #[tokio::test]
    async fn partner_list_filters_to_partner_items() {
        let state = sample_state();
        let app = build_partner_router(state);
        let response = app
            .oneshot(Request::builder()
                .uri("/items")
                .body(Body::empty()).unwrap())
            .await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: ItemListResponse = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body.total, 1);
        assert_eq!(body.items[0].id, "mft.partner-onboard-self");
    }

    #[tokio::test]
    async fn partner_submit_requires_partner_id_header() {
        let state = sample_state();
        let app = build_partner_router(state);
        let response = app
            .oneshot(Request::builder()
                .method("POST")
                .uri("/items/mft.partner-onboard-self/submit")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"inputs": {}}"#)).unwrap())
            .await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn approve_rejects_non_admin() {
        let state = sample_state();
        let app = build_router(state);
        let response = app
            .oneshot(Request::builder()
                .method("POST")
                .uri("/requests/00000000-0000-0000-0000-000000000000/approve")
                .header("x-ao-role", "operator")
                .header("content-type", "application/json")
                .body(Body::from("{}")).unwrap())
            .await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn internal_submit_creates_request() {
        let state = sample_state();
        let app = build_router(state);
        let response = app
            .oneshot(Request::builder()
                .method("POST")
                .uri("/items/mft.request-transfer/submit")
                .header("x-ao-role", "operator")
                .header("x-ao-user-id", "alice")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"inputs": {"partner_id": "PART-0001"}}"#)).unwrap())
            .await.unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let req: SubmittedRequest = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(req.state, RequestState::Approved);
        assert_eq!(req.catalog_id, "mft.request-transfer");
    }
}
