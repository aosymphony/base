//! # catalog — self-service catalog for the AO Platform
//!
//! Shared data model for the self-service catalog surface. Every AO
//! product registers a set of [`CatalogItem`]s describing operations
//! that non-admin users (operators, partners, business users) may
//! request without direct admin access. Items are backed by either a
//! WGE workflow file or a direct API handler.
//!
//! ## Three consumer layers
//!
//! 1. **CLI** — each product's `-cli` crate exposes a `self-service`
//!    subcommand which lists, describes, and submits catalog items.
//! 2. **REST API** — `api-server` mounts catalog endpoints under
//!    `/api/v1/<product>/self-service/` for admin-scoped requests and
//!    `/api/v1/partner/self-service/` for partner-scoped ones.
//! 3. **Future GUI** — the same catalog schema drives the future
//!    portal; no parallel data model needed.
//!
//! ## Role model
//!
//! [`SelfServiceRole`] partitions catalog items by who may request
//! them. This is the primary guardrail — partner-facing items live in
//! their own scope and never leak admin capabilities.
//!
//! ## Request lifecycle
//!
//! A [`SubmittedRequest`] moves through states: `Draft → Submitted →
//! Approved → InProgress → Completed | Failed | Cancelled`. Approval
//! is optional per item (`require_approval` on the catalog item); when
//! true, a request waits in `Submitted` until an admin advances it.
//!
//! ## Backing modes
//!
//! [`BackingMode`] decides what actually executes:
//!
//! - `WgeWorkflow { path }` — runs a WGE workflow YAML (preferred for
//!   anything non-trivial)
//! - `DirectApi { handler }` — invokes a registered handler by name
//!   for simple read-mostly items
//! - `AdminOnly` — exists purely to appear in the catalog with a
//!   documentation link; the "request" is for an admin to do it
//!
//! ## Example catalog entry
//!
//! ```yaml
//! id: mft.request-transfer
//! title: Request a one-off MFT transfer
//! description: Submit a partner → partner file transfer using an approved template.
//! product: ao-mft
//! role: operator
//! require_approval: false
//! backing:
//!   kind: wge_workflow
//!   path: workflows/mft/request-transfer.yaml
//! parameters:
//!   - name: partner_id
//!     label: Partner ID
//!     kind: string
//!     required: true
//!   - name: file_path
//!     label: File path to transfer
//!     kind: string
//!     required: true
//! ```

#![forbid(unsafe_code)]

#[cfg(feature = "rest")]
pub mod rest;

// ─── Partner-auth seam ─────────────────────────────────────────────
//
// Auth abstraction for partner bearer tokens, mirroring the
// `rest::WorkflowDispatcher` pattern: the server depends on this trait;
// the concrete implementation (mft's PartnerRegistry) is injected by the
// composition root. Keeping it here — not feature-gated behind `rest` —
// lets the mft engine implement it without pulling the axum stack, and
// keeps the API server free of any direct `mft` dependency.

/// A partner identity verified from a bearer token.
#[derive(Debug, Clone)]
pub struct VerifiedPartner {
    /// The partner this token authorises.
    pub partner_id: String,
    /// Allow-list of operations the token grants (e.g. "submit", "status").
    pub scopes: Vec<String>,
}

/// Verifies partner bearer tokens. Implemented by the MFT partner registry
/// (in the `mft` product); consumed by the API server's partner-auth
/// middleware as `Arc<dyn PartnerTokenVerifier>`.
#[async_trait::async_trait]
pub trait PartnerTokenVerifier: Send + Sync {
    /// Verify `token`; on success return the partner identity + scopes.
    /// The error is opaque (the server maps any failure to 401).
    async fn verify_token(&self, token: &str) -> Result<VerifiedPartner, String>;
}

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

// ═══════════════════════════════════════════════════════════════════
// Catalog schema
// ═══════════════════════════════════════════════════════════════════

/// A single operation users may request via the self-service surface.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogItem {
    /// Stable identifier. Convention: `<product>.<verb>` e.g. `mft.request-transfer`.
    pub id: String,

    /// Short human-readable title (one line).
    pub title: String,

    /// Longer human-readable description.
    pub description: String,

    /// Owning AO product.
    pub product: Product,

    /// Who may request this item.
    pub role: SelfServiceRole,

    /// Whether a submitted request waits for admin approval.
    #[serde(default)]
    pub require_approval: bool,

    /// What actually runs when the request is fulfilled.
    pub backing: BackingMode,

    /// Parameters the requester must/may supply at submit time.
    #[serde(default)]
    pub parameters: Vec<CatalogParameter>,

    /// Optional tags for browsing.
    #[serde(default)]
    pub tags: Vec<String>,

    /// Optional SLA hint surfaced to requesters.
    #[serde(default)]
    pub sla_hint: Option<String>,
}

/// Products in the AO Platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Product {
    AoFoundation,
    AoWge,
    AoDsc,
    AoPct,
    AoMig,
    AoObs,
    AoMft,
}

impl Product {
    /// Shortname used in aoctl and REST paths: `foundation`, `wge`, ...
    pub fn shortname(self) -> &'static str {
        match self {
            Self::AoFoundation => "foundation",
            Self::AoWge => "wge",
            Self::AoDsc => "dsc",
            Self::AoPct => "pct",
            Self::AoMig => "mig",
            Self::AoObs => "obs",
            Self::AoMft => "mft",
        }
    }
}

/// Who is allowed to request a catalog item.
///
/// The order of variants from most-trusted to least-trusted matters:
/// higher-privileged roles can see lower-privileged items in their
/// catalog listing (an admin sees everything), but not vice versa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum SelfServiceRole {
    /// External trading partners — narrowest scope, token-authed.
    /// Surfaced under `/api/v1/partner/self-service/`.
    Partner,
    /// Internal business users — submit through admin-scoped routes
    /// but can only see business-oriented items.
    Business,
    /// Internal operators — can request operational items (restart,
    /// drain, re-run, backup-now) but not destructive admin actions.
    Operator,
    /// Platform admins — see everything. Typically admins do NOT use
    /// the self-service surface (they use admin CLIs directly), but
    /// admins can submit on behalf of others.
    Admin,
}

/// What executes when the request is fulfilled.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackingMode {
    /// Run a WGE workflow YAML. Preferred for non-trivial items.
    WgeWorkflow {
        /// Path relative to the platform's workflow root.
        path: String,
        /// Optional default variables layered before user input.
        #[serde(default)]
        defaults: BTreeMap<String, String>,
    },
    /// Invoke a named handler registered at startup. Simple read-mostly.
    DirectApi {
        /// Handler name, e.g. "mft.list-my-transfers".
        handler: String,
    },
    /// This item exists only as documentation; a "request" is a
    /// ticket for an admin. Useful for items that require human judgement.
    AdminOnly {
        /// Doc URL or markdown path explaining how to engage admins.
        contact_doc: String,
    },
}

/// One parameter that a catalog item accepts at request-submit time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogParameter {
    pub name: String,
    pub label: String,
    pub kind: ParameterKind,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParameterKind {
    String,
    Integer,
    Boolean,
    Duration,
    Path,
    PartnerId,
    AssetId,
    Select,
}

// ═══════════════════════════════════════════════════════════════════
// Submitted-request lifecycle
// ═══════════════════════════════════════════════════════════════════

/// A single submitted request flowing through the lifecycle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmittedRequest {
    pub id: Uuid,
    pub catalog_id: String,
    pub requester: Requester,
    pub submitted_at: DateTime<Utc>,
    pub state: RequestState,
    pub inputs: BTreeMap<String, serde_json::Value>,
    pub approvals: Vec<Approval>,
    #[serde(default)]
    pub execution: Option<Execution>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Requester {
    /// Internal user authenticated via the platform JWT.
    User { id: String, role: SelfServiceRole },
    /// Partner authenticated via a long-lived partner token.
    Partner { partner_id: String },
    /// Automation acting on behalf of another user.
    Automation { actor_id: String, on_behalf_of: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestState {
    Draft,
    Submitted,
    Approved,
    InProgress,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Approval {
    pub at: DateTime<Utc>,
    pub by: String,
    pub verdict: ApprovalVerdict,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalVerdict {
    Approved,
    Rejected,
}

/// Execution record — what actually ran when the request fulfilled.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Execution {
    pub started_at: DateTime<Utc>,
    #[serde(default)]
    pub finished_at: Option<DateTime<Utc>>,
    pub backend: ExecutionBackend,
    #[serde(default)]
    pub log_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExecutionBackend {
    /// Fulfilled via WGE workflow run.
    WgeRun { run_id: String, workflow: String },
    /// Fulfilled via direct API handler.
    DirectApi { handler: String },
    /// Admin-performed; free-text.
    AdminManual { admin_id: String },
}

// ═══════════════════════════════════════════════════════════════════
// Catalog loader
// ═══════════════════════════════════════════════════════════════════

/// In-memory catalog: the union of every product's registered items.
#[derive(Debug, Default, Clone)]
pub struct Catalog {
    items: BTreeMap<String, CatalogItem>,
}

impl Catalog {
    pub fn new() -> Self { Self::default() }

    /// Register a single item. Returns `Err` if the id already exists.
    pub fn register(&mut self, item: CatalogItem) -> Result<(), CatalogError> {
        if self.items.contains_key(&item.id) {
            return Err(CatalogError::DuplicateId(item.id));
        }
        self.items.insert(item.id.clone(), item);
        Ok(())
    }

    /// Load a directory of YAML catalog files (recursive one level deep).
    pub fn load_directory(&mut self, dir: &Path) -> Result<usize, CatalogError> {
        if !dir.is_dir() {
            return Err(CatalogError::NotADirectory(dir.display().to_string()));
        }
        let mut count = 0;
        for entry in std::fs::read_dir(dir).map_err(|e| CatalogError::Io(e.to_string()))? {
            let entry = entry.map_err(|e| CatalogError::Io(e.to_string()))?;
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("yaml") {
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| CatalogError::Io(format!("{}: {}", path.display(), e)))?;
                let item: CatalogItem = serde_yaml::from_str(&text)
                    .map_err(|e| CatalogError::Parse(format!("{}: {}", path.display(), e)))?;
                self.register(item)?;
                count += 1;
            }
        }
        Ok(count)
    }

    /// List items visible to the given role.
    pub fn list_for_role(&self, role: SelfServiceRole) -> Vec<&CatalogItem> {
        self.items.values()
            .filter(|i| i.role <= role)
            .collect()
    }

    /// Get a single item by id (role-restricted).
    pub fn get_for_role(&self, id: &str, role: SelfServiceRole) -> Option<&CatalogItem> {
        let item = self.items.get(id)?;
        if item.role <= role { Some(item) } else { None }
    }

    /// All items (use sparingly — admins only).
    pub fn all(&self) -> impl Iterator<Item = &CatalogItem> {
        self.items.values()
    }

    pub fn len(&self) -> usize { self.items.len() }
    pub fn is_empty(&self) -> bool { self.items.is_empty() }
}

// ═══════════════════════════════════════════════════════════════════
// Validation
// ═══════════════════════════════════════════════════════════════════

/// Validate inputs against a catalog item's parameters. Returns the
/// normalised input map on success.
pub fn validate_inputs(
    item: &CatalogItem,
    inputs: &BTreeMap<String, serde_json::Value>,
) -> Result<BTreeMap<String, serde_json::Value>, CatalogError> {
    let mut out = BTreeMap::new();
    for p in &item.parameters {
        match inputs.get(&p.name) {
            Some(v) => {
                type_check(p, v)?;
                out.insert(p.name.clone(), v.clone());
            }
            None if p.required && p.default.is_none() => {
                return Err(CatalogError::MissingRequired(p.name.clone()));
            }
            None => {
                if let Some(d) = &p.default {
                    out.insert(p.name.clone(), d.clone());
                }
            }
        }
    }
    // Reject unknown keys — catch typos early.
    for key in inputs.keys() {
        if !item.parameters.iter().any(|p| p.name == *key) {
            return Err(CatalogError::UnknownParameter(key.clone()));
        }
    }
    Ok(out)
}

fn type_check(p: &CatalogParameter, v: &serde_json::Value) -> Result<(), CatalogError> {
    use serde_json::Value::*;
    let ok = match p.kind {
        ParameterKind::String | ParameterKind::Path
        | ParameterKind::Duration | ParameterKind::PartnerId
        | ParameterKind::AssetId  | ParameterKind::Select => matches!(v, String(_)),
        ParameterKind::Integer    => matches!(v, Number(n) if n.is_i64() || n.is_u64()),
        ParameterKind::Boolean    => matches!(v, Bool(_)),
    };
    if !ok {
        return Err(CatalogError::TypeMismatch {
            param: p.name.clone(),
            expected: format!("{:?}", p.kind),
        });
    }
    if let ParameterKind::Select = p.kind {
        if let String(s) = v {
            if !p.options.contains(s) {
                return Err(CatalogError::InvalidSelect {
                    param: p.name.clone(),
                    got: s.clone(),
                    allowed: p.options.clone(),
                });
            }
        }
    }
    Ok(())
}

// ═══════════════════════════════════════════════════════════════════
// Errors
// ═══════════════════════════════════════════════════════════════════

#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("duplicate catalog id: {0}")]
    DuplicateId(String),
    #[error("not a directory: {0}")]
    NotADirectory(String),
    #[error("I/O error: {0}")]
    Io(String),
    #[error("YAML parse error: {0}")]
    Parse(String),
    #[error("missing required parameter: {0}")]
    MissingRequired(String),
    #[error("unknown parameter: {0}")]
    UnknownParameter(String),
    #[error("type mismatch for parameter {param}: expected {expected}")]
    TypeMismatch { param: String, expected: String },
    #[error("invalid value for select parameter {param}: got {got:?}, allowed {allowed:?}")]
    InvalidSelect { param: String, got: String, allowed: Vec<String> },
}

// ═══════════════════════════════════════════════════════════════════
// Helpers for constructing new requests
// ═══════════════════════════════════════════════════════════════════

impl SubmittedRequest {
    pub fn new(
        item: &CatalogItem,
        requester: Requester,
        inputs: BTreeMap<String, serde_json::Value>,
    ) -> Result<Self, CatalogError> {
        let normalised = validate_inputs(item, &inputs)?;
        let initial_state = if item.require_approval {
            RequestState::Submitted
        } else {
            RequestState::Approved
        };
        Ok(Self {
            id: Uuid::new_v4(),
            catalog_id: item.id.clone(),
            requester,
            submitted_at: Utc::now(),
            state: initial_state,
            inputs: normalised,
            approvals: Vec::new(),
            execution: None,
        })
    }

    pub fn approve(&mut self, by: &str, note: Option<String>) {
        self.approvals.push(Approval {
            at: Utc::now(),
            by: by.to_string(),
            verdict: ApprovalVerdict::Approved,
            note,
        });
        if self.state == RequestState::Submitted {
            self.state = RequestState::Approved;
        }
    }

    pub fn reject(&mut self, by: &str, note: Option<String>) {
        self.approvals.push(Approval {
            at: Utc::now(),
            by: by.to_string(),
            verdict: ApprovalVerdict::Rejected,
            note,
        });
        self.state = RequestState::Cancelled;
    }

    pub fn start(&mut self, backend: ExecutionBackend) {
        self.execution = Some(Execution {
            started_at: Utc::now(),
            finished_at: None,
            backend,
            log_ref: None,
        });
        self.state = RequestState::InProgress;
    }

    pub fn complete(&mut self, log_ref: Option<String>) {
        if let Some(exec) = self.execution.as_mut() {
            exec.finished_at = Some(Utc::now());
            exec.log_ref = log_ref;
        }
        self.state = RequestState::Completed;
    }

    pub fn fail(&mut self, log_ref: Option<String>) {
        if let Some(exec) = self.execution.as_mut() {
            exec.finished_at = Some(Utc::now());
            exec.log_ref = log_ref;
        }
        self.state = RequestState::Failed;
    }
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_item() -> CatalogItem {
        CatalogItem {
            id: "mft.request-transfer".into(),
            title: "Request a one-off MFT transfer".into(),
            description: "Submit a partner → partner file transfer using an approved template.".into(),
            product: Product::AoMft,
            role: SelfServiceRole::Operator,
            require_approval: false,
            backing: BackingMode::WgeWorkflow {
                path: "workflows/mft/request-transfer.yaml".into(),
                defaults: BTreeMap::new(),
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
                CatalogParameter {
                    name: "protocol".into(),
                    label: "Protocol".into(),
                    kind: ParameterKind::Select,
                    required: false,
                    default: Some(json!("sftp")),
                    description: None,
                    options: vec!["sftp".into(), "as2".into(), "oftp2".into(), "pesit".into()],
                },
            ],
            tags: vec!["mft".into(), "transfer".into()],
            sla_hint: Some("typically completes in under 5 minutes".into()),
        }
    }

    #[test]
    fn product_shortnames_match_convention() {
        assert_eq!(Product::AoFoundation.shortname(), "foundation");
        assert_eq!(Product::AoWge.shortname(), "wge");
        assert_eq!(Product::AoMft.shortname(), "mft");
    }

    #[test]
    fn role_ordering_partner_below_admin() {
        assert!(SelfServiceRole::Partner < SelfServiceRole::Admin);
        assert!(SelfServiceRole::Operator < SelfServiceRole::Admin);
        assert!(SelfServiceRole::Partner < SelfServiceRole::Business);
    }

    #[test]
    fn catalog_registers_and_rejects_duplicates() {
        let mut cat = Catalog::new();
        cat.register(sample_item()).unwrap();
        let err = cat.register(sample_item()).unwrap_err();
        assert!(matches!(err, CatalogError::DuplicateId(_)));
    }

    #[test]
    fn list_for_role_filters_higher_scoped() {
        let mut cat = Catalog::new();
        let mut admin_item = sample_item();
        admin_item.id = "admin.only".into();
        admin_item.role = SelfServiceRole::Admin;
        cat.register(sample_item()).unwrap();
        cat.register(admin_item).unwrap();
        let partner = cat.list_for_role(SelfServiceRole::Partner);
        assert_eq!(partner.len(), 0);
        let operator = cat.list_for_role(SelfServiceRole::Operator);
        assert_eq!(operator.len(), 1);
        let admin = cat.list_for_role(SelfServiceRole::Admin);
        assert_eq!(admin.len(), 2);
    }

    #[test]
    fn validate_inputs_accepts_valid() {
        let item = sample_item();
        let mut inputs = BTreeMap::new();
        inputs.insert("partner_id".into(), json!("PART-0001"));
        inputs.insert("protocol".into(), json!("as2"));
        let out = validate_inputs(&item, &inputs).unwrap();
        assert_eq!(out["partner_id"], json!("PART-0001"));
        assert_eq!(out["protocol"], json!("as2"));
    }

    #[test]
    fn validate_inputs_applies_default() {
        let item = sample_item();
        let mut inputs = BTreeMap::new();
        inputs.insert("partner_id".into(), json!("PART-0001"));
        let out = validate_inputs(&item, &inputs).unwrap();
        assert_eq!(out["protocol"], json!("sftp"));   // default applied
    }

    #[test]
    fn validate_inputs_rejects_missing_required() {
        let item = sample_item();
        let inputs = BTreeMap::new();
        let err = validate_inputs(&item, &inputs).unwrap_err();
        assert!(matches!(err, CatalogError::MissingRequired(p) if p == "partner_id"));
    }

    #[test]
    fn validate_inputs_rejects_unknown_key() {
        let item = sample_item();
        let mut inputs = BTreeMap::new();
        inputs.insert("partner_id".into(), json!("PART-0001"));
        inputs.insert("typo_field".into(), json!("oops"));
        let err = validate_inputs(&item, &inputs).unwrap_err();
        assert!(matches!(err, CatalogError::UnknownParameter(_)));
    }

    #[test]
    fn validate_inputs_rejects_bad_select() {
        let item = sample_item();
        let mut inputs = BTreeMap::new();
        inputs.insert("partner_id".into(), json!("PART-0001"));
        inputs.insert("protocol".into(), json!("carrier-pigeon"));
        let err = validate_inputs(&item, &inputs).unwrap_err();
        assert!(matches!(err, CatalogError::InvalidSelect { .. }));
    }

    #[test]
    fn submitted_request_lifecycle() {
        let item = sample_item();
        let mut inputs = BTreeMap::new();
        inputs.insert("partner_id".into(), json!("PART-0001"));
        let mut req = SubmittedRequest::new(
            &item,
            Requester::User { id: "alice".into(), role: SelfServiceRole::Operator },
            inputs,
        ).unwrap();
        assert_eq!(req.state, RequestState::Approved);   // auto, no approval required
        req.start(ExecutionBackend::WgeRun {
            run_id: "run-123".into(),
            workflow: "workflows/mft/request-transfer.yaml".into(),
        });
        assert_eq!(req.state, RequestState::InProgress);
        req.complete(Some("logs/run-123.log".into()));
        assert_eq!(req.state, RequestState::Completed);
    }

    #[test]
    fn approval_required_item_waits_in_submitted_state() {
        let mut item = sample_item();
        item.require_approval = true;
        let mut inputs = BTreeMap::new();
        inputs.insert("partner_id".into(), json!("PART-0001"));
        let mut req = SubmittedRequest::new(
            &item,
            Requester::Partner { partner_id: "PART-0001".into() },
            inputs,
        ).unwrap();
        assert_eq!(req.state, RequestState::Submitted);
        req.approve("admin-bob", Some("partner verified".into()));
        assert_eq!(req.state, RequestState::Approved);
        assert_eq!(req.approvals.len(), 1);
    }

    #[test]
    fn rejection_marks_cancelled() {
        let mut item = sample_item();
        item.require_approval = true;
        let mut inputs = BTreeMap::new();
        inputs.insert("partner_id".into(), json!("PART-0001"));
        let mut req = SubmittedRequest::new(
            &item,
            Requester::Partner { partner_id: "PART-0001".into() },
            inputs,
        ).unwrap();
        req.reject("admin-bob", Some("partner not yet verified".into()));
        assert_eq!(req.state, RequestState::Cancelled);
    }

    #[test]
    fn yaml_round_trip_preserves_item() {
        let item = sample_item();
        let y = serde_yaml::to_string(&item).unwrap();
        let round: CatalogItem = serde_yaml::from_str(&y).unwrap();
        assert_eq!(round.id, item.id);
        assert_eq!(round.parameters.len(), item.parameters.len());
        assert_eq!(round.role, item.role);
    }
}
