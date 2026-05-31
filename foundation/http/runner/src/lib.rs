//! # http-runner
//!
//! Generic HTTP transport seam shared across AO's REST-based
//! discoverers. The crate defines:
//!
//! * [`HttpRequest`] / [`HttpMethod`] / [`HttpResponse`] — the
//!   wire-level types the trait operates on.
//! * [`HttpError`] — **transport-layer** failures only (DNS, TCP,
//!   TLS, circuit-breaker open, opaque runner internal). HTTP
//!   status codes are NOT errors at this layer; the runner
//!   surfaces them in `HttpResponse.status` and the consumer
//!   decides how to map status → its own taxonomy.
//! * [`HttpRunner`] — the async trait every transport implements.
//! * [`MockHttpRunner`] — in-memory test double. Fixtures are
//!   keyed by request path; each fixture is a complete
//!   [`HttpResponse`] (status + body + headers) so tests can
//!   simulate 200, 401, 500, etc. without per-consumer
//!   conventions.
//!
//! # Why status codes are not errors
//!
//! The original ONTAP-specific HttpRunner returned an enum that
//! mixed transport errors with HTTP status codes (e.g. an `Auth`
//! variant for 401). That works for one consumer but doesn't
//! generalise — different REST APIs surface auth failures with
//! different status codes (some use 403, some use 419, some use
//! 401), and what counts as a "schema parse error" lives in the
//! consumer, not the runner. By keeping status codes out of
//! [`HttpError`], the runner stays a pure transport concern.

#![forbid(unsafe_code)]

pub mod auth;

use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Mutex;
use thiserror::Error;

/// HTTP method. Currently the methods AO actually uses; extend
/// as new REST clients land.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
    Patch,
}

impl HttpMethod {
    /// Wire-format method string.
    pub fn as_str(&self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Delete => "DELETE",
            HttpMethod::Patch => "PATCH",
        }
    }
}

/// A single HTTP request. `path` is **relative** — the runner is
/// responsible for prefixing the base URL and attaching auth
/// headers. `headers` and `body` are optional for ergonomics on
/// the common GET case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl HttpRequest {
    /// Convenience constructor for a header-less, body-less GET.
    /// The shape used by every existing AO REST client today.
    pub fn get(path: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Get,
            path: path.into(),
            headers: Vec::new(),
            body: None,
        }
    }
}

/// HTTP response — what the runner returns for any successful
/// request-response cycle, *including* non-2xx status codes.
/// Consumers inspect `status` and decide whether to treat it as
/// an application-level error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

impl HttpResponse {
    /// Convenience constructor for a 200 OK with a JSON body.
    pub fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            body: body.into(),
            headers: Vec::new(),
        }
    }

    /// True if the status code is in `[200, 300)`.
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Transport-layer failure. Crucially does NOT include any HTTP
/// status. Status codes (including 401, 403, 5xx, etc.) live in
/// [`HttpResponse.status`] and the consumer interprets them.
#[derive(Debug, Error)]
pub enum HttpError {
    /// DNS resolution, TCP connect, request-send, response-receive,
    /// timeout — anything that prevented us from getting an HTTP
    /// status code in the first place.
    #[error("transport: {0}")]
    Transport(String),

    /// TLS handshake or certificate-verification failure (including
    /// configured-pin mismatch). Distinguished from `Transport`
    /// because retry logic differs — TLS failures rarely succeed
    /// on retry.
    #[error("tls: {0}")]
    Tls(String),

    /// Circuit breaker is Open for this host — the request was
    /// not attempted. The cooldown window tells the caller how
    /// long to back off.
    #[error("circuit open for host {host} (cooldown {cooldown_secs}s)")]
    CircuitOpen { host: String, cooldown_secs: u64 },

    /// Catch-all for opaque runner-internal failures. Prefer the
    /// more specific variants where applicable.
    #[error("runner: {0}")]
    Runner(String),
}

/// HTTP transport seam. Production impls wrap `reqwest`;
/// [`MockHttpRunner`] returns pre-canned [`HttpResponse`]s for
/// tests.
#[async_trait]
pub trait HttpRunner: Send + Sync {
    /// Execute the request. Return value:
    ///
    /// * `Ok(HttpResponse)` for any HTTP request-response cycle
    ///   that completed at the wire level — INCLUDING non-2xx
    ///   responses. The consumer inspects `.status` and decides.
    /// * `Err(HttpError)` only for transport-layer failures (no
    ///   HTTP status was observed) or circuit-breaker rejection.
    async fn run(&self, req: &HttpRequest) -> Result<HttpResponse, HttpError>;
}

/// Blanket impl so `Arc<T>` is itself an `HttpRunner` when `T` is.
/// Lets callers share one runner across multiple consumers
/// (e.g. an `Arc<MockHttpRunner>` seeded once and read for both
/// the test's view and the wrapper's delegate).
#[async_trait]
impl<T: HttpRunner + ?Sized> HttpRunner for std::sync::Arc<T> {
    async fn run(&self, req: &HttpRequest) -> Result<HttpResponse, HttpError> {
        (**self).run(req).await
    }
}

/// In-memory test double. Seed per-path responses; unseeded
/// paths return [`HttpError::Transport`] with a "no fixture"
/// message.
///
/// # Examples
///
/// ```text
/// let runner = MockHttpRunner::new()
///     .with_response("/api/v1/dags", HttpResponse::ok(b"{\"dags\": []}".to_vec()));
///
/// let resp = runner.run(&HttpRequest::get("/api/v1/dags")).await.unwrap();
/// assert_eq!(resp.status, 200);
/// ```
pub struct MockHttpRunner {
    responses: Mutex<HashMap<String, HttpResponse>>,
    /// Sequence-based responses — useful for paginated walks where
    /// the same URL is hit multiple times with different bodies and
    /// the slice expects each call to return the next page. Cursor
    /// advances per call against this path. Sequences take
    /// precedence over the single-response map.
    sequences: Mutex<HashMap<String, Vec<HttpResponse>>>,
    cursors: Mutex<HashMap<String, usize>>,
    calls: Mutex<Vec<HttpRequest>>,
}

impl MockHttpRunner {
    pub fn new() -> Self {
        Self {
            responses: Mutex::new(HashMap::new()),
            sequences: Mutex::new(HashMap::new()),
            cursors: Mutex::new(HashMap::new()),
            calls: Mutex::new(Vec::new()),
        }
    }

    /// Seed a response for a given path. Builder-style — chains.
    pub fn with_response(self, path: impl Into<String>, response: HttpResponse) -> Self {
        self.responses
            .lock()
            .unwrap()
            .insert(path.into(), response);
        self
    }

    /// Convenience: seed a 200 OK with a string body. The most
    /// common test case.
    pub fn with_ok_body(self, path: impl Into<String>, body: impl Into<String>) -> Self {
        self.with_response(path, HttpResponse::ok(body.into().into_bytes()))
    }

    /// Convenience: seed a status-code-only response with empty
    /// body. Useful for testing 401/403/500 paths.
    pub fn with_status(self, path: impl Into<String>, status: u16) -> Self {
        self.with_response(
            path,
            HttpResponse {
                status,
                body: Vec::new(),
                headers: Vec::new(),
            },
        )
    }

    /// Seed a sequence of responses for a given path — useful for
    /// paginated walks where each successive call should return the
    /// next page. The cursor advances per call; when the sequence
    /// is exhausted the runner returns the LAST response in the
    /// sequence (sticky terminal state — most paginated walks send
    /// a short-page sentinel as the terminal response and stop
    /// iterating).
    ///
    /// Sequences take precedence over [`with_response`]. The two
    /// can coexist on different paths in the same runner.
    pub fn with_sequence(
        self,
        path: impl Into<String>,
        responses: Vec<HttpResponse>,
    ) -> Self {
        let p = path.into();
        self.sequences.lock().unwrap().insert(p.clone(), responses);
        self.cursors.lock().unwrap().insert(p, 0);
        self
    }

    /// Convenience: sequence of 200-OK string bodies (common for
    /// happy-path multi-page walks).
    pub fn with_ok_sequence<S: Into<String>>(
        self,
        path: impl Into<String>,
        bodies: Vec<S>,
    ) -> Self {
        let responses = bodies
            .into_iter()
            .map(|b| HttpResponse::ok(b.into().into_bytes()))
            .collect();
        self.with_sequence(path, responses)
    }

    /// Snapshot of all requests received in call order.
    pub fn calls(&self) -> Vec<HttpRequest> {
        self.calls.lock().unwrap().clone()
    }
}

impl Default for MockHttpRunner {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl HttpRunner for MockHttpRunner {
    async fn run(&self, req: &HttpRequest) -> Result<HttpResponse, HttpError> {
        self.calls.lock().unwrap().push(req.clone());
        // Sequences take precedence: pop the cursor's response then
        // advance it (saturating at the last entry — so post-sequence
        // calls keep returning the terminal response).
        {
            let sequences = self.sequences.lock().unwrap();
            if let Some(seq) = sequences.get(&req.path) {
                if !seq.is_empty() {
                    let mut cursors = self.cursors.lock().unwrap();
                    let idx = cursors.get(&req.path).copied().unwrap_or(0);
                    let response = seq.get(idx).cloned()
                        .unwrap_or_else(|| seq.last().unwrap().clone());
                    let next = (idx + 1).min(seq.len().saturating_sub(1));
                    cursors.insert(req.path.clone(), next);
                    return Ok(response);
                }
            }
        }
        let responses = self.responses.lock().unwrap();
        match responses.get(&req.path) {
            None => Err(HttpError::Transport(format!(
                "no fixture for {}",
                req.path
            ))),
            Some(resp) => Ok(resp.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mock_returns_seeded_response() {
        let runner = MockHttpRunner::new().with_ok_body("/foo", "hello");
        let resp = runner.run(&HttpRequest::get("/foo")).await.unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"hello");
    }

    #[tokio::test]
    async fn mock_unseeded_path_is_transport_error() {
        let runner = MockHttpRunner::new();
        let err = runner.run(&HttpRequest::get("/missing")).await.unwrap_err();
        match err {
            HttpError::Transport(msg) => assert!(msg.contains("/missing")),
            other => panic!("expected Transport, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn mock_records_calls_in_order() {
        let runner = MockHttpRunner::new()
            .with_ok_body("/a", "1")
            .with_ok_body("/b", "2");
        let _ = runner.run(&HttpRequest::get("/a")).await;
        let _ = runner.run(&HttpRequest::get("/b")).await;
        let calls = runner.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].path, "/a");
        assert_eq!(calls[1].path, "/b");
    }

    #[tokio::test]
    async fn mock_supports_status_only_fixtures() {
        let runner = MockHttpRunner::new().with_status("/auth", 401);
        let resp = runner.run(&HttpRequest::get("/auth")).await.unwrap();
        assert_eq!(resp.status, 401);
        assert!(!resp.is_success());
        assert!(resp.body.is_empty());
    }

    #[tokio::test]
    async fn mock_sequence_advances_cursor_per_call() {
        let runner = MockHttpRunner::new().with_ok_sequence(
            "/page",
            vec!["page0", "page1", "page2"],
        );
        let r0 = runner.run(&HttpRequest::get("/page")).await.unwrap();
        let r1 = runner.run(&HttpRequest::get("/page")).await.unwrap();
        let r2 = runner.run(&HttpRequest::get("/page")).await.unwrap();
        assert_eq!(r0.body, b"page0");
        assert_eq!(r1.body, b"page1");
        assert_eq!(r2.body, b"page2");
    }

    #[tokio::test]
    async fn mock_sequence_sticks_at_terminal_response() {
        // Post-sequence calls keep returning the LAST response so
        // paginated walks that test the terminal short-page exit
        // can repeatedly hit the same fixture.
        let runner = MockHttpRunner::new().with_ok_sequence(
            "/page",
            vec!["page0", "TERM"],
        );
        let _ = runner.run(&HttpRequest::get("/page")).await;
        let r1 = runner.run(&HttpRequest::get("/page")).await.unwrap();
        let r2 = runner.run(&HttpRequest::get("/page")).await.unwrap();
        let r3 = runner.run(&HttpRequest::get("/page")).await.unwrap();
        assert_eq!(r1.body, b"TERM");
        assert_eq!(r2.body, b"TERM");
        assert_eq!(r3.body, b"TERM");
    }

    #[tokio::test]
    async fn mock_sequence_takes_precedence_over_single_response() {
        let runner = MockHttpRunner::new()
            .with_ok_body("/page", "single-body-ignored")
            .with_ok_sequence("/page", vec!["from-seq"]);
        let r = runner.run(&HttpRequest::get("/page")).await.unwrap();
        assert_eq!(r.body, b"from-seq");
    }

    #[tokio::test]
    async fn mock_sequence_and_single_responses_coexist_on_different_paths() {
        let runner = MockHttpRunner::new()
            .with_ok_body("/single", "S")
            .with_ok_sequence("/seq", vec!["A", "B"]);
        assert_eq!(runner.run(&HttpRequest::get("/single")).await.unwrap().body,
            b"S");
        assert_eq!(runner.run(&HttpRequest::get("/seq")).await.unwrap().body,
            b"A");
        assert_eq!(runner.run(&HttpRequest::get("/seq")).await.unwrap().body,
            b"B");
        // /single still returns S after multiple calls.
        assert_eq!(runner.run(&HttpRequest::get("/single")).await.unwrap().body,
            b"S");
    }

    #[test]
    fn http_method_as_str() {
        assert_eq!(HttpMethod::Get.as_str(), "GET");
        assert_eq!(HttpMethod::Post.as_str(), "POST");
        assert_eq!(HttpMethod::Patch.as_str(), "PATCH");
    }

    #[test]
    fn response_is_success_classifies_correctly() {
        assert!(HttpResponse::ok(b"".to_vec()).is_success());
        assert!(!HttpResponse {
            status: 401,
            body: Vec::new(),
            headers: Vec::new()
        }
        .is_success());
        assert!(!HttpResponse {
            status: 500,
            body: Vec::new(),
            headers: Vec::new()
        }
        .is_success());
    }
}
