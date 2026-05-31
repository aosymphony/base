//! # http-runner-reqwest
//!
//! Minimal `reqwest`-backed [`HttpRunner`] implementation.
//!
//! ## Phase 5.3b.1a status — scaffold
//!
//! This crate is the simplest possible production HTTP runner: it
//! constructs a `reqwest::Client`, executes the request, and maps
//! the response into [`HttpResponse`] + [`HttpError`]. There is
//! **no** circuit breaker, **no** TLS pinning, **no** retry/backoff,
//! **no** observability emission. All of those will come from
//! extracting the full `ReqwestRunner` out of `discover-storage`
//! in a follow-up sub-arc (5.3b.1a-full). This scaffold exists so
//! the airflow driver in 5.3b.1b has something real to call against
//! a local Airflow test instance, while the heavy refactor proceeds
//! independently.
//!
//! ## What this crate intentionally does NOT do
//!
//! * No `https_only` enforcement — the airflow driver will run
//!   against `http://localhost:8080` test instances.
//! * No connection-pool tuning.
//! * No timeout enforcement at the runner level — caller's
//!   responsibility (wrap calls in `tokio::time::timeout`).
//! * No auth — the airflow driver constructs auth headers itself
//!   and passes them in `HttpRequest.headers`.
//! * No 401 → breaker-failure mapping. Status codes flow through
//!   to the consumer untouched.

#![forbid(unsafe_code)]

pub mod breaker;
pub mod reqwest_runner;
pub mod tls_pin;

pub use reqwest_runner::{ReqwestRunner, RunnerBuildError};

use async_trait::async_trait;
use reqwest::Client;

use foundation_http_runner::{HttpError, HttpMethod, HttpRequest, HttpResponse, HttpRunner};

/// Minimal reqwest-backed runner.
///
/// Holds a `reqwest::Client` and a base URL. Each `run()` call
/// joins the base URL with the request's relative path, executes,
/// and returns. Headers from `HttpRequest.headers` are attached
/// verbatim.
pub struct MinimalReqwestRunner {
    client: Client,
    base_url: String,
}

impl MinimalReqwestRunner {
    /// Construct a new runner. `base_url` should NOT have a
    /// trailing slash — the per-request `path` is expected to
    /// start with `/`.
    pub fn new(base_url: impl Into<String>) -> Result<Self, BuildError> {
        let client = Client::builder()
            .build()
            .map_err(|e| BuildError::ClientBuild(e.to_string()))?;
        Ok(Self {
            client,
            base_url: base_url.into(),
        })
    }

    /// Construct using a caller-supplied client. Useful when the
    /// caller wants specific timeouts or other reqwest-level
    /// configuration.
    pub fn with_client(base_url: impl Into<String>, client: Client) -> Self {
        Self {
            client,
            base_url: base_url.into(),
        }
    }
}

/// Errors during runner construction. Distinct from [`HttpError`]
/// because they happen pre-flight, not as part of any request.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("reqwest client build failed: {0}")]
    ClientBuild(String),
}

#[async_trait]
impl HttpRunner for MinimalReqwestRunner {
    async fn run(&self, req: &HttpRequest) -> Result<HttpResponse, HttpError> {
        let url = format!("{}{}", self.base_url, req.path);
        let method = match req.method {
            HttpMethod::Get => reqwest::Method::GET,
            HttpMethod::Post => reqwest::Method::POST,
            HttpMethod::Put => reqwest::Method::PUT,
            HttpMethod::Delete => reqwest::Method::DELETE,
            HttpMethod::Patch => reqwest::Method::PATCH,
        };

        let mut builder = self.client.request(method, &url);
        for (k, v) in &req.headers {
            builder = builder.header(k, v);
        }
        if let Some(body) = &req.body {
            builder = builder.body(body.clone());
        }

        let resp = builder
            .send()
            .await
            .map_err(|e| classify_send_error(&e))?;

        let status = resp.status().as_u16();
        let headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str().to_string(),
                    v.to_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        let body = resp
            .bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| HttpError::Transport(format!("body read: {e}")))?;

        Ok(HttpResponse {
            status,
            body,
            headers,
        })
    }
}

/// Map a reqwest send error into our [`HttpError`] taxonomy. The
/// minimal runner does not distinguish TLS errors from other
/// transport errors at this layer — that's a job for the
/// production runner with `rustls` introspection.
fn classify_send_error(e: &reqwest::Error) -> HttpError {
    let msg = e.to_string();
    if e.is_timeout() {
        HttpError::Transport(format!("timeout: {msg}"))
    } else if e.is_connect() {
        HttpError::Transport(format!("connect: {msg}"))
    } else if e.is_request() {
        HttpError::Transport(format!("request: {msg}"))
    } else {
        HttpError::Transport(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_constructs_with_default_client() {
        let r = MinimalReqwestRunner::new("https://example.com");
        assert!(r.is_ok(), "runner build should succeed");
    }

    #[test]
    fn runner_with_caller_client_constructs() {
        let client = reqwest::Client::new();
        let _r = MinimalReqwestRunner::with_client("https://example.com", client);
        // No assertion needed — compilation alone proves the API
        // surface is usable.
    }

    #[tokio::test]
    async fn runner_returns_transport_error_for_unreachable_host() {
        // 192.0.2.0/24 is TEST-NET-1 (RFC 5737) — guaranteed
        // unroutable. Bound the call so a slow CI host doesn't
        // hang.
        let runner = MinimalReqwestRunner::new("http://192.0.2.1:9999")
            .expect("runner build");
        let req = HttpRequest::get("/health");
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(35),
            runner.run(&req),
        )
        .await;
        // Either we got a transport error (expected) or the
        // timeout fired (also OK — confirms unreachable).
        match result {
            Ok(Err(HttpError::Transport(_))) => {} // expected
            Ok(Err(other)) => panic!("expected Transport error, got {other:?}"),
            Ok(Ok(resp)) => panic!("unexpected success: {resp:?}"),
            Err(_) => {} // timeout is acceptable proof of unreachable
        }
    }
}
