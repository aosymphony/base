//! # request-store — persistent store for self-service requests
//!
//! A typed wrapper over [`foundation_kv_store::KvStore`] that stores
//! [`SubmittedRequest`] values with:
//!
//! - **Primary key**: `req:<uuid>`
//! - **Secondary indices** (maintained by this crate, not the store):
//!   - by state:         `idx:state:<state>:<uuid>`
//!   - by requester:     `idx:requester:<user_or_partner_id>:<uuid>`
//!   - by catalog item:  `idx:catalog:<catalog_id>:<uuid>`
//!
//! All writes are atomic: the primary record and all secondary index
//! entries commit together via a single [`WriteTxn`].
//!
//! ## Column families used
//!
//! | CF | Purpose |
//! |---|---|
//! | `requests` | primary records (`req:<uuid>` → JSON of `SubmittedRequest`) |
//! | `request_idx` | secondary indices (`idx:...` → empty value, presence-only) |
//!
//! ## Why presence-only index values
//!
//! Secondary index entries don't need values — the existence of the
//! key is the signal. Keeping them empty avoids the need to keep them
//! in sync with the primary record on every update; index maintenance
//! becomes pure add/remove, not replace.
//!
//! ## Usage
//!
//! ```no_run
//! # use std::sync::Arc;
//! # use foundation_request_store::RequestStore;
//! # use foundation_kv_store::KvStore;
//! # async fn example(kv: Arc<dyn KvStore>) -> Result<(), Box<dyn std::error::Error>> {
//! let store = RequestStore::new(kv).await?;
//!
//! // After catalog constructs a SubmittedRequest, persist it:
//! # use foundation_catalog::{SubmittedRequest, Requester, SelfServiceRole, RequestState};
//! # use std::collections::BTreeMap;
//! # use chrono::Utc;
//! # use uuid::Uuid;
//! # let req = SubmittedRequest {
//! #     id: Uuid::new_v4(), catalog_id: "mft.request-transfer".into(),
//! #     requester: Requester::User { id: "alice".into(), role: SelfServiceRole::Operator },
//! #     submitted_at: Utc::now(), state: RequestState::Submitted,
//! #     inputs: BTreeMap::new(), approvals: vec![], execution: None };
//! store.insert(&req).await?;
//!
//! // Later: pull all requests in Submitted state for the approval queue.
//! let pending = store.list_by_state(RequestState::Submitted, 100).await?;
//!
//! // Or all requests submitted by one user:
//! let alices = store.list_by_user("alice", 100).await?;
//! # Ok(()) }
//! ```

#![forbid(unsafe_code)]

#[cfg(feature = "rest-sink")]
pub mod sink;

use std::sync::Arc;

use foundation_catalog::{Requester, RequestState, SubmittedRequest};
use foundation_kv_store::{
    ColumnFamily, KvError, KvStore, ScanRange, WriteTxn,
};
use thiserror::Error;
use uuid::Uuid;

// ═══════════════════════════════════════════════════════════════════
// Errors
// ═══════════════════════════════════════════════════════════════════

#[derive(Debug, Error)]
pub enum RequestStoreError {
    #[error("request not found: {0}")]
    NotFound(Uuid),

    #[error("invalid state transition: {from:?} -> {to:?}")]
    InvalidTransition { from: RequestState, to: RequestState },

    #[error("kv store error: {0}")]
    Kv(#[from] KvError),

    #[error("serialization error: {0}")]
    Serde(String),
}

impl From<serde_json::Error> for RequestStoreError {
    fn from(e: serde_json::Error) -> Self {
        Self::Serde(e.to_string())
    }
}

pub type RequestStoreResult<T> = Result<T, RequestStoreError>;

// ═══════════════════════════════════════════════════════════════════
// Keys
// ═══════════════════════════════════════════════════════════════════

/// Primary key: `req:<uuid>`.
fn primary_key(id: Uuid) -> Vec<u8> {
    format!("req:{id}").into_bytes()
}

/// Secondary: `idx:state:<state>:<uuid>`.
fn state_index_key(state: RequestState, id: Uuid) -> Vec<u8> {
    format!("idx:state:{}:{id}", state_str(state)).into_bytes()
}

/// Secondary: `idx:requester:<who>:<uuid>`.
fn requester_index_key(requester: &Requester, id: Uuid) -> Vec<u8> {
    match requester {
        Requester::User { id: user_id, .. } => {
            format!("idx:requester:user:{user_id}:{id}").into_bytes()
        }
        Requester::Partner { partner_id } => {
            format!("idx:requester:partner:{partner_id}:{id}").into_bytes()
        }
        Requester::Automation { actor_id, .. } => {
            format!("idx:requester:automation:{actor_id}:{id}").into_bytes()
        }
    }
}

/// Secondary: `idx:catalog:<catalog_id>:<uuid>`.
fn catalog_index_key(catalog_id: &str, id: Uuid) -> Vec<u8> {
    format!("idx:catalog:{catalog_id}:{id}").into_bytes()
}

fn state_str(s: RequestState) -> &'static str {
    match s {
        RequestState::Draft      => "draft",
        RequestState::Submitted  => "submitted",
        RequestState::Approved   => "approved",
        RequestState::InProgress => "in_progress",
        RequestState::Completed  => "completed",
        RequestState::Failed     => "failed",
        RequestState::Cancelled  => "cancelled",
    }
}

/// Extract the UUID from a primary or index key.
fn uuid_suffix(key: &[u8]) -> Option<Uuid> {
    let s = std::str::from_utf8(key).ok()?;
    let last = s.rsplit(':').next()?;
    Uuid::parse_str(last).ok()
}

// ═══════════════════════════════════════════════════════════════════
// RequestStore
// ═══════════════════════════════════════════════════════════════════

/// Typed store for [`SubmittedRequest`] backed by any
/// [`KvStore`] implementation.
///
/// Cloning the store is cheap: it's an `Arc`-wrapped handle to the
/// underlying KV store plus the two column-family handles.
#[derive(Clone)]
pub struct RequestStore {
    kv: Arc<dyn KvStore>,
    cf_requests: ColumnFamily,
    cf_index: ColumnFamily,
}

impl RequestStore {
    /// Open a RequestStore against the given KV store. The two
    /// column families `requests` and `request_idx` will be
    /// auto-created if the KV backend allows it.
    pub async fn new(kv: Arc<dyn KvStore>) -> RequestStoreResult<Self> {
        let cf_requests = kv.cf("requests")?;
        let cf_index = kv.cf("request_idx")?;
        Ok(Self { kv, cf_requests, cf_index })
    }

    // ---------------- writes ----------------

    /// Insert a new request. Overwrites any existing record with the
    /// same UUID (caller should ensure UUIDs are fresh; Uuid::v4
    /// collision probability is negligible).
    pub async fn insert(&self, req: &SubmittedRequest) -> RequestStoreResult<()> {
        let bytes = serde_json::to_vec(req)?;
        let mut txn = self.kv.begin_rw().await?;
        txn.put(&self.cf_requests, &primary_key(req.id), &bytes).await?;
        self.write_indices(&mut txn, req).await?;
        txn.commit().await?;
        Ok(())
    }

    /// Replace an existing request atomically, maintaining indices.
    /// If the state changed, the old state index is removed and the
    /// new one written.
    pub async fn update(&self, req: &SubmittedRequest) -> RequestStoreResult<()> {
        // Load the existing version to know which indices to prune.
        let existing = self.get(req.id).await?;
        let bytes = serde_json::to_vec(req)?;
        let mut txn = self.kv.begin_rw().await?;
        if let Some(old) = existing {
            self.delete_indices(&mut txn, &old).await?;
        }
        txn.put(&self.cf_requests, &primary_key(req.id), &bytes).await?;
        self.write_indices(&mut txn, req).await?;
        txn.commit().await?;
        Ok(())
    }

    /// Transition a request to a new state. Returns an error if the
    /// transition is invalid (e.g. Completed -> Submitted).
    pub async fn transition(
        &self,
        id: Uuid,
        new_state: RequestState,
    ) -> RequestStoreResult<SubmittedRequest> {
        let mut req = self.get(id).await?.ok_or(RequestStoreError::NotFound(id))?;
        if !is_valid_transition(req.state, new_state) {
            return Err(RequestStoreError::InvalidTransition {
                from: req.state,
                to: new_state,
            });
        }
        req.state = new_state;
        self.update(&req).await?;
        Ok(req)
    }

    /// Delete a request and all its indices.
    pub async fn delete(&self, id: Uuid) -> RequestStoreResult<()> {
        let existing = self.get(id).await?;
        if let Some(req) = existing {
            let mut txn = self.kv.begin_rw().await?;
            txn.delete(&self.cf_requests, &primary_key(id)).await?;
            self.delete_indices(&mut txn, &req).await?;
            txn.commit().await?;
        }
        Ok(())
    }

    // ---------------- reads ----------------

    /// Fetch a single request by UUID.
    pub async fn get(&self, id: Uuid) -> RequestStoreResult<Option<SubmittedRequest>> {
        match self.kv.get(&self.cf_requests, &primary_key(id)).await? {
            None => Ok(None),
            Some(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        }
    }

    /// List all requests in a given state. Returns at most `limit`
    /// results (0 = unlimited).
    pub async fn list_by_state(
        &self,
        state: RequestState,
        limit: usize,
    ) -> RequestStoreResult<Vec<SubmittedRequest>> {
        let prefix = format!("idx:state:{}:", state_str(state)).into_bytes();
        self.resolve_index_prefix(prefix, limit).await
    }

    /// List all requests submitted by a specific user (by user ID).
    pub async fn list_by_user(
        &self,
        user_id: &str,
        limit: usize,
    ) -> RequestStoreResult<Vec<SubmittedRequest>> {
        let prefix = format!("idx:requester:user:{user_id}:").into_bytes();
        self.resolve_index_prefix(prefix, limit).await
    }

    /// List all requests submitted by a specific partner.
    pub async fn list_by_partner(
        &self,
        partner_id: &str,
        limit: usize,
    ) -> RequestStoreResult<Vec<SubmittedRequest>> {
        let prefix = format!("idx:requester:partner:{partner_id}:").into_bytes();
        self.resolve_index_prefix(prefix, limit).await
    }

    /// List all requests for a specific catalog item.
    pub async fn list_by_catalog(
        &self,
        catalog_id: &str,
        limit: usize,
    ) -> RequestStoreResult<Vec<SubmittedRequest>> {
        let prefix = format!("idx:catalog:{catalog_id}:").into_bytes();
        self.resolve_index_prefix(prefix, limit).await
    }

    /// List every request in the store (operator-only; typically
    /// used for backups and metrics, never for partner responses).
    pub async fn list_all(&self, limit: usize) -> RequestStoreResult<Vec<SubmittedRequest>> {
        let rows = self
            .kv
            .scan(
                &self.cf_requests,
                ScanRange::prefix("req:").with_limit(limit),
            )
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for (_, v) in rows {
            out.push(serde_json::from_slice(&v)?);
        }
        Ok(out)
    }

    /// Count requests in a given state.
    pub async fn count_by_state(&self, state: RequestState) -> RequestStoreResult<usize> {
        let prefix = format!("idx:state:{}:", state_str(state)).into_bytes();
        let rows = self
            .kv
            .scan(&self.cf_index, ScanRange::prefix(prefix))
            .await?;
        Ok(rows.len())
    }

    // ---------------- helpers ----------------

    async fn resolve_index_prefix(
        &self,
        prefix: Vec<u8>,
        limit: usize,
    ) -> RequestStoreResult<Vec<SubmittedRequest>> {
        let rows = self
            .kv
            .scan(&self.cf_index, ScanRange::prefix(prefix).with_limit(limit))
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for (k, _) in rows {
            if let Some(id) = uuid_suffix(&k) {
                if let Some(req) = self.get(id).await? {
                    out.push(req);
                }
            }
        }
        Ok(out)
    }

    async fn write_indices(
        &self,
        txn: &mut Box<dyn WriteTxn>,
        req: &SubmittedRequest,
    ) -> RequestStoreResult<()> {
        txn.put(&self.cf_index, &state_index_key(req.state, req.id), b"").await?;
        txn.put(&self.cf_index, &requester_index_key(&req.requester, req.id), b"").await?;
        txn.put(&self.cf_index, &catalog_index_key(&req.catalog_id, req.id), b"").await?;
        Ok(())
    }

    async fn delete_indices(
        &self,
        txn: &mut Box<dyn WriteTxn>,
        req: &SubmittedRequest,
    ) -> RequestStoreResult<()> {
        txn.delete(&self.cf_index, &state_index_key(req.state, req.id)).await?;
        txn.delete(&self.cf_index, &requester_index_key(&req.requester, req.id)).await?;
        txn.delete(&self.cf_index, &catalog_index_key(&req.catalog_id, req.id)).await?;
        Ok(())
    }
}

// ═══════════════════════════════════════════════════════════════════
// State machine
// ═══════════════════════════════════════════════════════════════════

/// Whether `from -> to` is a valid state transition.
///
/// ```text
///    Draft ───► Submitted ───► Approved ───► InProgress ───► Completed
///                │                │                │
///                ▼                ▼                ▼
///            Cancelled        Failed          Failed
/// ```
pub fn is_valid_transition(from: RequestState, to: RequestState) -> bool {
    use RequestState::*;
    matches!(
        (from, to),
        (Draft,      Submitted)
        | (Draft,    Cancelled)
        | (Submitted, Approved)
        | (Submitted, Cancelled)
        | (Submitted, Failed)
        | (Approved,  InProgress)
        | (Approved,  Cancelled)
        | (Approved,  Failed)
        | (InProgress, Completed)
        | (InProgress, Failed)
        | (InProgress, Cancelled)
    )
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use foundation_catalog::SelfServiceRole;
    use foundation_kv_store::{
        mock::MockKvStore,
    };
    use chrono::Utc;
    use std::collections::BTreeMap;

    fn sample_request(id: Uuid, state: RequestState, user: &str) -> SubmittedRequest {
        SubmittedRequest {
            id,
            catalog_id: "mft.request-transfer".into(),
            requester: Requester::User {
                id: user.into(),
                role: SelfServiceRole::Operator,
            },
            submitted_at: Utc::now(),
            state,
            inputs: {
                let mut m = BTreeMap::new();
                m.insert("partner_id".into(), serde_json::json!("PART-1"));
                m
            },
            approvals: vec![],
            execution: None,
        }
    }

    async fn mkstore() -> RequestStore {
        let kv = Arc::new(MockKvStore::new());
        RequestStore::new(kv).await.unwrap()
    }

    #[tokio::test]
    async fn insert_then_get_returns_request() {
        let store = mkstore().await;
        let id = Uuid::new_v4();
        let req = sample_request(id, RequestState::Submitted, "alice");
        store.insert(&req).await.unwrap();
        let got = store.get(id).await.unwrap().unwrap();
        assert_eq!(got.id, id);
        assert_eq!(got.state, RequestState::Submitted);
    }

    #[tokio::test]
    async fn get_unknown_returns_none() {
        let store = mkstore().await;
        let got = store.get(Uuid::new_v4()).await.unwrap();
        assert!(got.is_none());
    }

    #[tokio::test]
    async fn list_by_state_filters_correctly() {
        let store = mkstore().await;
        for _ in 0..3 {
            let r = sample_request(Uuid::new_v4(), RequestState::Submitted, "alice");
            store.insert(&r).await.unwrap();
        }
        for _ in 0..2 {
            let r = sample_request(Uuid::new_v4(), RequestState::Approved, "alice");
            store.insert(&r).await.unwrap();
        }
        let subs = store.list_by_state(RequestState::Submitted, 0).await.unwrap();
        let appr = store.list_by_state(RequestState::Approved, 0).await.unwrap();
        assert_eq!(subs.len(), 3);
        assert_eq!(appr.len(), 2);
    }

    #[tokio::test]
    async fn list_by_user_filters_correctly() {
        let store = mkstore().await;
        for _ in 0..4 {
            let r = sample_request(Uuid::new_v4(), RequestState::Submitted, "alice");
            store.insert(&r).await.unwrap();
        }
        for _ in 0..1 {
            let r = sample_request(Uuid::new_v4(), RequestState::Submitted, "bob");
            store.insert(&r).await.unwrap();
        }
        let alice = store.list_by_user("alice", 0).await.unwrap();
        let bob = store.list_by_user("bob", 0).await.unwrap();
        assert_eq!(alice.len(), 4);
        assert_eq!(bob.len(), 1);
    }

    #[tokio::test]
    async fn list_by_partner_sees_partner_requests_only() {
        let store = mkstore().await;
        let partner_req = SubmittedRequest {
            id: Uuid::new_v4(),
            catalog_id: "mft.partner-onboard-self".into(),
            requester: Requester::Partner { partner_id: "PART-42".into() },
            submitted_at: Utc::now(),
            state: RequestState::Submitted,
            inputs: BTreeMap::new(),
            approvals: vec![],
            execution: None,
        };
        store.insert(&partner_req).await.unwrap();
        // Also insert a user request to verify isolation
        let user_req = sample_request(Uuid::new_v4(), RequestState::Submitted, "alice");
        store.insert(&user_req).await.unwrap();

        let found = store.list_by_partner("PART-42", 0).await.unwrap();
        assert_eq!(found.len(), 1);
        let other = store.list_by_partner("PART-99", 0).await.unwrap();
        assert!(other.is_empty());
    }

    #[tokio::test]
    async fn transition_happy_path() {
        let store = mkstore().await;
        let id = Uuid::new_v4();
        let req = sample_request(id, RequestState::Submitted, "alice");
        store.insert(&req).await.unwrap();
        let approved = store.transition(id, RequestState::Approved).await.unwrap();
        assert_eq!(approved.state, RequestState::Approved);
        let in_prog = store.transition(id, RequestState::InProgress).await.unwrap();
        assert_eq!(in_prog.state, RequestState::InProgress);
        let done = store.transition(id, RequestState::Completed).await.unwrap();
        assert_eq!(done.state, RequestState::Completed);
    }

    #[tokio::test]
    async fn transition_rejects_invalid_jump() {
        let store = mkstore().await;
        let id = Uuid::new_v4();
        let req = sample_request(id, RequestState::Submitted, "alice");
        store.insert(&req).await.unwrap();
        let err = store
            .transition(id, RequestState::Completed)
            .await
            .unwrap_err();
        assert!(matches!(err, RequestStoreError::InvalidTransition { .. }));
    }

    #[tokio::test]
    async fn transition_of_unknown_id_errors() {
        let store = mkstore().await;
        let err = store
            .transition(Uuid::new_v4(), RequestState::Approved)
            .await
            .unwrap_err();
        assert!(matches!(err, RequestStoreError::NotFound(_)));
    }

    #[tokio::test]
    async fn delete_removes_record_and_indices() {
        let store = mkstore().await;
        let id = Uuid::new_v4();
        let req = sample_request(id, RequestState::Submitted, "alice");
        store.insert(&req).await.unwrap();
        store.delete(id).await.unwrap();
        assert!(store.get(id).await.unwrap().is_none());
        let by_user = store.list_by_user("alice", 0).await.unwrap();
        assert!(by_user.is_empty());
        let by_state = store.list_by_state(RequestState::Submitted, 0).await.unwrap();
        assert!(by_state.is_empty());
    }

    #[tokio::test]
    async fn update_refreshes_state_index() {
        let store = mkstore().await;
        let id = Uuid::new_v4();
        let req = sample_request(id, RequestState::Submitted, "alice");
        store.insert(&req).await.unwrap();
        store.transition(id, RequestState::Approved).await.unwrap();
        let submitted = store.list_by_state(RequestState::Submitted, 0).await.unwrap();
        let approved = store.list_by_state(RequestState::Approved, 0).await.unwrap();
        assert_eq!(submitted.len(), 0);
        assert_eq!(approved.len(), 1);
    }

    #[tokio::test]
    async fn count_by_state_is_accurate() {
        let store = mkstore().await;
        for _ in 0..7 {
            let r = sample_request(Uuid::new_v4(), RequestState::Submitted, "alice");
            store.insert(&r).await.unwrap();
        }
        assert_eq!(store.count_by_state(RequestState::Submitted).await.unwrap(), 7);
        assert_eq!(store.count_by_state(RequestState::Approved).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn list_all_returns_every_record() {
        let store = mkstore().await;
        for _ in 0..5 {
            let r = sample_request(Uuid::new_v4(), RequestState::Submitted, "alice");
            store.insert(&r).await.unwrap();
        }
        let all = store.list_all(0).await.unwrap();
        assert_eq!(all.len(), 5);
    }

    #[tokio::test]
    async fn list_limit_is_enforced() {
        let store = mkstore().await;
        for _ in 0..10 {
            let r = sample_request(Uuid::new_v4(), RequestState::Submitted, "alice");
            store.insert(&r).await.unwrap();
        }
        let subset = store.list_by_state(RequestState::Submitted, 3).await.unwrap();
        assert_eq!(subset.len(), 3);
    }

    #[test]
    fn state_machine_transitions() {
        use RequestState::*;
        assert!(is_valid_transition(Draft, Submitted));
        assert!(is_valid_transition(Submitted, Approved));
        assert!(is_valid_transition(Approved, InProgress));
        assert!(is_valid_transition(InProgress, Completed));
        assert!(!is_valid_transition(Completed, Submitted));
        assert!(!is_valid_transition(Completed, Approved));
        assert!(!is_valid_transition(Failed, Approved));
    }

    #[test]
    fn uuid_suffix_parses_both_primary_and_index_keys() {
        let id = Uuid::new_v4();
        let pk = primary_key(id);
        let ik = state_index_key(RequestState::Submitted, id);
        assert_eq!(uuid_suffix(&pk), Some(id));
        assert_eq!(uuid_suffix(&ik), Some(id));
    }
}
