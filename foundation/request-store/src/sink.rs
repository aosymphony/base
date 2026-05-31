//! Adapter implementing `foundation_catalog::rest::RequestSink` over our
//! `RequestStore`. Enable with the `rest-sink` feature.
//!
//! This is the one piece of glue that turns a generic persistent
//! request store into something `api-server` can hand to
//! `SelfServiceState::with_sink()`.
//!
//! ## Usage
//!
//! In `api-server` startup code:
//!
//! ```ignore
//! use std::sync::Arc;
//! use foundation_kv_embedded::RedbKv;               // or foundation_kv_tikv::TikvKv
//! use foundation_request_store::{RequestStore, sink::RequestStoreSink};
//! use foundation_catalog::rest::SelfServiceState;
//! use foundation_catalog::{Catalog, Product};
//!
//! // 1. Open the KV backend
//! let kv = RedbKv::open("/var/lib/ao/kv").await?;
//!
//! // 2. Wrap it in a typed request store
//! let store = RequestStore::new(kv.clone()).await?;
//!
//! // 3. Adapt it to RequestSink
//! let sink = Arc::new(RequestStoreSink::new(store));
//!
//! // 4. Build the self-service state for a product
//! let cat = Catalog::new();
//! let state = SelfServiceState::with_sink(Product::AoMft, cat, sink);
//! ```

use std::sync::Arc;

use foundation_catalog::rest::RequestSink;
use foundation_catalog::SubmittedRequest;
use async_trait::async_trait;
use uuid::Uuid;

use crate::RequestStore;

/// Adapter that presents a [`RequestStore`] as a
/// [`RequestSink`](foundation_catalog::rest::RequestSink).
pub struct RequestStoreSink {
    store: Arc<RequestStore>,
}

impl RequestStoreSink {
    pub fn new(store: RequestStore) -> Self {
        Self { store: Arc::new(store) }
    }

    pub fn from_arc(store: Arc<RequestStore>) -> Self {
        Self { store }
    }

    /// Expose the inner store for callers that need richer queries
    /// (list-by-state, list-by-partner, transition).
    pub fn store(&self) -> &Arc<RequestStore> {
        &self.store
    }
}

#[async_trait]
impl RequestSink for RequestStoreSink {
    async fn insert(&self, req: &SubmittedRequest) -> Result<(), String> {
        self.store.insert(req).await.map_err(|e| e.to_string())
    }

    async fn get(&self, id: Uuid) -> Result<Option<SubmittedRequest>, String> {
        self.store.get(id).await.map_err(|e| e.to_string())
    }

    async fn list(&self) -> Result<Vec<SubmittedRequest>, String> {
        // Unbounded list. Production callers should prefer list_by_state
        // / list_by_partner / list_by_user on the underlying store; this
        // method exists only to satisfy the RequestSink trait surface.
        self.store.list_all(0).await.map_err(|e| e.to_string())
    }

    async fn update(&self, req: &SubmittedRequest) -> Result<(), String> {
        self.store.update(req).await.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation_catalog::{Requester, RequestState, SelfServiceRole, SubmittedRequest};
    use foundation_kv_store::mock::MockKvStore;
    use chrono::Utc;
    use std::collections::BTreeMap;

    fn sample_request(id: Uuid, user: &str) -> SubmittedRequest {
        SubmittedRequest {
            id,
            catalog_id: "mft.request-transfer".into(),
            requester: Requester::User {
                id: user.into(),
                role: SelfServiceRole::Operator,
            },
            submitted_at: Utc::now(),
            state: RequestState::Submitted,
            inputs: BTreeMap::new(),
            approvals: vec![],
            execution: None,
        }
    }

    async fn mksink() -> RequestStoreSink {
        let kv = Arc::new(MockKvStore::new());
        let store = RequestStore::new(kv).await.unwrap();
        RequestStoreSink::new(store)
    }

    #[tokio::test]
    async fn adapter_insert_then_get_returns_request() {
        let sink = mksink().await;
        let id = Uuid::new_v4();
        let req = sample_request(id, "alice");
        sink.insert(&req).await.unwrap();
        let got = sink.get(id).await.unwrap().unwrap();
        assert_eq!(got.id, id);
    }

    #[tokio::test]
    async fn adapter_get_unknown_returns_none() {
        let sink = mksink().await;
        let got = sink.get(Uuid::new_v4()).await.unwrap();
        assert!(got.is_none());
    }

    #[tokio::test]
    async fn adapter_list_returns_all_inserted_requests() {
        let sink = mksink().await;
        for _ in 0..5 {
            let r = sample_request(Uuid::new_v4(), "alice");
            sink.insert(&r).await.unwrap();
        }
        let all = sink.list().await.unwrap();
        assert_eq!(all.len(), 5);
    }

    #[tokio::test]
    async fn adapter_update_refreshes_record() {
        let sink = mksink().await;
        let id = Uuid::new_v4();
        let mut req = sample_request(id, "alice");
        sink.insert(&req).await.unwrap();
        // Approvals flip the state through approve()
        req.approve("admin", Some("ok".into()));
        sink.update(&req).await.unwrap();
        let got = sink.get(id).await.unwrap().unwrap();
        assert_eq!(got.approvals.len(), 1);
    }

    #[tokio::test]
    async fn adapter_exposes_underlying_store() {
        let sink = mksink().await;
        // Sanity: we can reach the store-level API via accessor.
        let count = sink
            .store()
            .count_by_state(RequestState::Submitted)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
}
