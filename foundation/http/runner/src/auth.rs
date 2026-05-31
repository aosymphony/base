//! Per-request auth-header strategies for [`HttpRunner`]
//! consumers.
//!
//! # Model
//!
//! [`AuthHeaders`] is a per-request strategy that returns a list
//! of `(name, value)` headers to attach. Impls are stateless —
//! they don't track per-request state; for stateful auth (e.g.
//! SPNEGO multi-round negotiation) a different shape is needed
//! and is not yet in this crate.
//!
//! [`AuthenticatedRunner<R>`] wraps any [`HttpRunner`] and an
//! [`AuthHeaders`]; per request it clones the request, attaches
//! the auth headers, and delegates to the inner runner.
//!
//! # Moved from airflow in Phase 5.3b.1a-full.3a
//!
//! These types lived in `ao-discover-workflow-airflow::auth`
//! through Phase 5.3b.1c. They moved here so every driver
//! (airflow, storage, future workflow drivers, and eventual
//! ao-ai protect/archive/etc.) can share the same auth
//! composition without cross-product dependencies after the
//! planned split into `ao-dsc` / `ao-obs` / `ao-ai`.

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};

use crate::{HttpError, HttpRequest, HttpResponse, HttpRunner};

/// Strategy for attaching auth headers to an outgoing
/// [`HttpRequest`]. Stateless — implementations don't track
/// per-request state.
pub trait AuthHeaders: Send + Sync {
    /// Return the headers `(name, value)` to attach to the
    /// request. May be empty for the no-auth case.
    fn headers(&self) -> Vec<(String, String)>;
}

/// HTTP Basic auth: `Authorization: Basic <base64(user:password)>`.
pub struct BasicAuthHeaders {
    encoded: String,
}

impl BasicAuthHeaders {
    pub fn new(user: &str, password: &str) -> Self {
        let raw = format!("{user}:{password}");
        let encoded = BASE64.encode(raw.as_bytes());
        Self {
            encoded: format!("Basic {encoded}"),
        }
    }
}

impl AuthHeaders for BasicAuthHeaders {
    fn headers(&self) -> Vec<(String, String)> {
        vec![("Authorization".to_string(), self.encoded.clone())]
    }
}

/// Bearer token (typically a JWT):
/// `Authorization: Bearer <token>`.
pub struct BearerAuthHeaders {
    header: String,
}

impl BearerAuthHeaders {
    pub fn new(token: &str) -> Self {
        Self {
            header: format!("Bearer {token}"),
        }
    }
}

impl AuthHeaders for BearerAuthHeaders {
    fn headers(&self) -> Vec<(String, String)> {
        vec![("Authorization".to_string(), self.header.clone())]
    }
}

/// Wraps any [`HttpRunner`] and an [`AuthHeaders`]; attaches
/// auth headers to every outgoing request before delegating.
///
/// The wrapper is generic over the inner runner so production
/// code uses `AuthenticatedRunner<ReqwestRunner>` (or the
/// Minimal variant) and tests use
/// `AuthenticatedRunner<MockHttpRunner>`.
pub struct AuthenticatedRunner<R: HttpRunner> {
    inner: R,
    auth: Box<dyn AuthHeaders>,
}

impl<R: HttpRunner> AuthenticatedRunner<R> {
    pub fn new(inner: R, auth: Box<dyn AuthHeaders>) -> Self {
        Self { inner, auth }
    }
}

#[async_trait]
impl<R: HttpRunner> HttpRunner for AuthenticatedRunner<R> {
    async fn run(&self, req: &HttpRequest) -> Result<HttpResponse, HttpError> {
        // Clone-and-extend: don't mutate the caller's request.
        let mut authed = req.clone();
        authed.headers.extend(self.auth.headers());
        self.inner.run(&authed).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MockHttpRunner;
    use std::sync::Arc;

    #[test]
    fn basic_auth_encodes_user_password() {
        let h = BasicAuthHeaders::new("admin", "secret");
        let headers = h.headers();
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].0, "Authorization");
        // base64("admin:secret") = "YWRtaW46c2VjcmV0"
        assert_eq!(headers[0].1, "Basic YWRtaW46c2VjcmV0");
    }

    #[test]
    fn bearer_auth_emits_token_with_prefix() {
        let h = BearerAuthHeaders::new("eyJhbGciOi.test.token");
        let headers = h.headers();
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].0, "Authorization");
        assert_eq!(headers[0].1, "Bearer eyJhbGciOi.test.token");
    }

    #[tokio::test]
    async fn authenticated_runner_attaches_headers_per_request() {
        let inner = MockHttpRunner::new().with_ok_body("/foo", r#"{"ok":true}"#);
        let auth: Box<dyn AuthHeaders> =
            Box::new(BasicAuthHeaders::new("admin", "secret"));
        let wrapped = AuthenticatedRunner::new(inner, auth);

        let req = HttpRequest::get("/foo");
        let resp = wrapped.run(&req).await.expect("ok");
        assert_eq!(resp.status, 200);
    }

    #[tokio::test]
    async fn authenticated_runner_does_not_mutate_caller_request() {
        let inner = MockHttpRunner::new().with_ok_body("/foo", "{}");
        let auth: Box<dyn AuthHeaders> = Box::new(BearerAuthHeaders::new("abc"));
        let wrapped = AuthenticatedRunner::new(inner, auth);

        let req = HttpRequest::get("/foo");
        let _ = wrapped.run(&req).await.expect("ok");

        assert!(req.headers.is_empty(), "caller's req was mutated");
    }

    #[tokio::test]
    async fn authenticated_runner_composes_with_shared_arc_inner() {
        let inner = Arc::new(
            MockHttpRunner::new()
                .with_ok_body("/a", "{}")
                .with_ok_body("/b", "{}"),
        );
        let auth: Box<dyn AuthHeaders> =
            Box::new(BasicAuthHeaders::new("u", "p"));
        let wrapped = AuthenticatedRunner::new(Arc::clone(&inner), auth);
        let _ = wrapped.run(&HttpRequest::get("/a")).await;
        let _ = wrapped.run(&HttpRequest::get("/b")).await;

        let calls = inner.calls();
        assert_eq!(calls.len(), 2);
        for call in &calls {
            let auth_h = call
                .headers
                .iter()
                .find(|(k, _)| k == "Authorization")
                .expect("Authorization header attached");
            assert!(auth_h.1.starts_with("Basic "));
        }
    }
}
