//! Real HTTP transport for ONTAP REST, built on `reqwest` 0.12 +
//! `rustls` 0.23 (ring provider).
//!
//! # Phase 3.5 hardening
//!
//! Relative to the Phase 3 baseline this module adds:
//!
//! * **Error taxonomy.** Retryable and terminal failures are now
//!   surfaced as distinct [`OntapError`] variants —
//!   [`OntapError::Transport`] (DNS / TCP / timeout / request-send),
//!   [`OntapError::Tls`] (handshake / pin mismatch),
//!   [`OntapError::HttpStatus`] (non-2xx with URL preserved),
//!   [`OntapError::Auth`] (401/403), and
//!   [`OntapError::CircuitOpen`] (breaker short-circuit).
//! * **Retry jitter.** Full jitter — each sleep is `rand(0..backoff_ms)`.
//!   Avoids synchronized retry storms across many concurrent
//!   discoverers targeting the same cluster. (Reference: AWS
//!   Architecture Blog, "Exponential Backoff and Jitter".)
//! * **`tracing` spans.** One `ontap.http` span per `run()` call, with
//!   per-attempt `debug!` events carrying `attempt`, `elapsed_ms`,
//!   `error`. No subscriber is installed by this crate — consumers
//!   wire their own.
//! * **Per-host circuit breaker.** [`crate::breaker::CircuitBreaker`]
//!   opens after 5 consecutive terminal failures (or retry-loop
//!   exhaustions) and short-circuits for a 30 s cooldown before
//!   admitting a single probe.
//! * **Explicit connection pooling.** `pool_idle_timeout(90s)` and
//!   `pool_max_idle_per_host(8)` — conservative values aligned with
//!   typical ONTAP session limits. Overrides for unusual fleets are
//!   a future [`crate::StorageConfig`] extension.

#![forbid(unsafe_code)]
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rustls::RootCertStore;
use tracing::{debug, instrument, warn};

use foundation_http_runner::{HttpError, HttpMethod, HttpRequest, HttpResponse, HttpRunner};

use crate::breaker::{Admission, BreakerConfig, CircuitBreaker};
use crate::tls_pin::PinnedVerifier;

/// Backoff caps in milliseconds. Actual sleep is uniformly random in
/// `[0, cap_ms]` (full jitter). 4 attempts = initial + 3 retries.
const RETRY_BACKOFF_CAPS_MS: [u64; 3] = [200, 400, 800];

/// Conservative connection-pool limits aligned with typical ONTAP
/// session ceilings (cluster management LIFs often cap concurrent
/// REST sessions per client in the low tens). Reqwest defaults are
/// effectively unbounded, which can surprise small clusters.
const POOL_MAX_IDLE_PER_HOST: usize = 8;
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

// Phase 3.10d: metric emission moved behind
// `foundation_observability_metrics::RunnerRecorder`. This file no longer
// references `metric_names::*` or `ATTEMPT_LABELS` directly — every
// emission site became a method call on `self.recorder`.
use foundation_observability_metrics::{BreakerSource, RunnerRecorder};

/// reqwest-backed [`HttpRunner`]. One instance per host.
///
/// This runner is **auth-agnostic** — it executes raw requests with
/// whatever headers the caller attaches. To add auth, wrap with
/// [`foundation_http_runner::auth::AuthenticatedRunner`] using an
/// [`foundation_http_runner::auth::AuthHeaders`] impl. See
/// `discover-storage::creds_auth::KeyringCredsAuth` for the
/// storage-side example (keyring/env-var creds → Basic header).
pub struct ReqwestRunner {
    client: reqwest::Client,
    breaker: Arc<CircuitBreaker>,
    /// Per-runner metric emission helper. Owns the host label and
    /// the breaker-source tier; every emission from this runner
    /// goes through it.
    recorder: RunnerRecorder,
}

impl ReqwestRunner {
    /// Construct a runner for `host` using `creds_ref` resolved at
    /// every `run()` call. When `pin_sha256` is `Some(non_empty)`, a
    /// pinned rustls `ClientConfig` is installed via
    /// [`reqwest::ClientBuilder::use_preconfigured_tls`]; otherwise
    /// reqwest's default rustls verifier is used.
    pub fn new(
        host: impl Into<String>,
        pin_sha256: Option<Vec<u8>>,
    ) -> Result<Self, RunnerBuildError> {
        Self::new_with_breaker_cfg(host, pin_sha256, BreakerConfig::default())
    }

    /// Construct a runner with custom breaker tuning. Exposes
    /// `failure_threshold` and `cooldown` for callers that need them
    /// (e.g. integration tests with aggressive fail-open/fail-closed
    /// expectations, or deployments with unusual SLA envelopes). Most
    /// callers should use [`Self::new`].
    pub fn with_breaker(
        host: impl Into<String>,
        pin_sha256: Option<Vec<u8>>,
        failure_threshold: u32,
        cooldown: std::time::Duration,
    ) -> Result<Self, RunnerBuildError> {
        Self::new_with_breaker_cfg(
            host,
            pin_sha256,
            BreakerConfig { failure_threshold, cooldown },
        )
    }

    fn new_with_breaker_cfg(
        host: impl Into<String>,
        pin_sha256: Option<Vec<u8>>,
        breaker_cfg: BreakerConfig,
    ) -> Result<Self, RunnerBuildError> {
        // Runners built via the public `new` / `with_breaker` entry
        // points are not tier-resolved — the recorder labels the
        // source as `BreakerSource::Default`. The tier-aware path
        // goes through `new_with_breaker_arc`.
        let host = host.into();
        Self::new_with_breaker_arc(
            pin_sha256,
            Arc::new(CircuitBreaker::new(breaker_cfg)),
            RunnerRecorder::new(host, BreakerSource::Default),
        )
    }

    /// Construct a runner that shares an externally-owned breaker
    /// and uses a caller-supplied recorder. Used by
    /// higher-level orchestrators that share a single per-host
    /// breaker across every runner targeting the same host, and
    /// inject a recorder whose
    /// [`foundation_observability_metrics::BreakerSource`] matches the
    /// resolved config tier.
    pub fn new_with_breaker_arc(
        pin_sha256: Option<Vec<u8>>,
        breaker: Arc<CircuitBreaker>,
        recorder: RunnerRecorder,
    ) -> Result<Self, RunnerBuildError> {
        let builder = reqwest::Client::builder()
            .https_only(true)
            .timeout(REQUEST_TIMEOUT)
            .pool_idle_timeout(POOL_IDLE_TIMEOUT)
            .pool_max_idle_per_host(POOL_MAX_IDLE_PER_HOST)
            .user_agent("http-runner-reqwest/0.1 (+ao-ai-platform)");

        let builder = match pin_sha256 {
            Some(pin) if !pin.is_empty() => {
                ensure_crypto_provider_installed();
                let roots = default_root_store();
                let verifier = PinnedVerifier::new(roots, pin)
                    .map_err(|e| RunnerBuildError::Tls(format!("pin config: {e}")))?;
                let cfg = rustls::ClientConfig::builder()
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(verifier))
                    .with_no_client_auth();
                builder.use_preconfigured_tls(cfg)
            }
            _ => builder,
        };

        let client = builder
            .build()
            .map_err(|e| RunnerBuildError::Transport(format!("reqwest client build: {e}")))?;

        Ok(Self {
            client,
            breaker,
            recorder,
        })
    }

    fn url_for(&self, path: &str) -> String {
        format!("https://{}{}", self.recorder.host(), path)
    }
}

/// Errors at runner construction time. Distinct from
/// [`HttpError`] because these happen pre-flight, not as part of
/// any request execution.
#[derive(Debug, thiserror::Error)]
pub enum RunnerBuildError {
    /// TLS configuration failed (e.g. invalid pin bytes).
    #[error("runner TLS config: {0}")]
    Tls(String),
    /// Underlying HTTP client build failed.
    #[error("runner transport config: {0}")]
    Transport(String),
}

fn ensure_crypto_provider_installed() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn default_root_store() -> Arc<RootCertStore> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Arc::new(roots)
}

/// Full-jitter sleep: uniform in `[0, cap_ms]`. Returns the actual
/// slept duration in ms so the caller can record it as a histogram.
async fn jitter_sleep(cap_ms: u64) -> u64 {
    let slept = fastrand::u64(0..=cap_ms);
    tokio::time::sleep(Duration::from_millis(slept)).await;
    slept
}

#[async_trait]
impl HttpRunner for ReqwestRunner {
    #[instrument(
        name = "ontap.http",
        skip_all,
        fields(
            host = %self.recorder.host(),
            path = %req.path,
            method = ?req.method,
        ),
    )]
    async fn run(&self, req: &HttpRequest) -> Result<HttpResponse, HttpError> {
        use foundation_observability_metrics::{Attempt, HttpStatus};

        // Circuit breaker admission — rejects without a network call.
        let probe = match self.breaker.try_acquire() {
            Admission::Allow => {
                self.recorder.record_breaker_allow();
                false
            }
            Admission::Probe => {
                debug!("circuit breaker half-open: admitting probe");
                self.recorder.record_breaker_probe();
                true
            }
            Admission::Reject { cooldown_secs } => {
                warn!(cooldown_secs, "circuit breaker open; short-circuiting");
                self.recorder.record_breaker_short_circuit();
                self.recorder.record_http_outcome(HttpStatus::CircuitOpen);
                self.recorder
                    .record_run_total_attempts(HttpStatus::CircuitOpen, 0);
                return Err(HttpError::CircuitOpen {
                    host: self.recorder.host().to_string(),
                    cooldown_secs,
                });
            }
        };

        // Creds-resolution previously happened here. In the
        // decoupled runner the caller wraps with
        // `AuthenticatedRunner<ReqwestRunner>` using an
        // `AuthHeaders` impl; by the time a request reaches this
        // runner, the auth header is already on `req.headers`.
        let url = self.url_for(&req.path);
        let method = match req.method {
            HttpMethod::Get => reqwest::Method::GET,
            HttpMethod::Post => reqwest::Method::POST,
            HttpMethod::Put => reqwest::Method::PUT,
            HttpMethod::Delete => reqwest::Method::DELETE,
            HttpMethod::Patch => reqwest::Method::PATCH,
        };

        // Tracks the most recent transient outcome — used on
        // retry-exhaustion to decide what to return:
        //   * `LastTransient::Status(resp)` → return `Ok(resp)` so
        //     the caller sees the final 5xx/429.
        //   * `LastTransient::Transport(err)` → return `Err(err)` to
        //     surface the transport problem.
        let mut last_transient: Option<LastTransient> = None;
        let mut attempts_made: u32 = 0;

        #[allow(clippy::needless_range_loop)]
        for attempt_idx in 0..=RETRY_BACKOFF_CAPS_MS.len() {
            let attempt_no = attempt_idx as u32 + 1;
            attempts_made = attempt_no;
            let attempt_tag = Attempt::new(attempt_no)
                .expect("attempt index within 0..=RETRY_BACKOFF_CAPS_MS.len()");
            let started = Instant::now();

            let mut rb = self.client.request(method.clone(), &url);
            for (k, v) in &req.headers {
                rb = rb.header(k, v);
            }
            if let Some(body) = &req.body {
                rb = rb.body(body.clone());
            }
            let resp = rb.send().await;

            let outcome = classify(resp, &url).await;
            let metric_status = outcome.metric_status();
            let elapsed_ms = started.elapsed().as_millis() as u64;

            self.recorder
                .record_http_attempt_ms(metric_status, attempt_tag, elapsed_ms as f64);

            match outcome {
                Outcome::Done(http_resp) => {
                    debug!(attempt = attempt_no, elapsed_ms, status = http_resp.status, "done");
                    // Auth (401/403) is a "done" outcome from the
                    // runner's perspective (we don't retry it), but
                    // we DO record it as a breaker failure to preserve
                    // the original behavior — repeated auth failures
                    // at the same cluster should trip the breaker
                    // rather than continuing to slam the endpoint.
                    if http_resp.status == 401 || http_resp.status == 403 {
                        self.breaker.record_failure();
                    } else {
                        self.breaker.record_success();
                    }
                    self.recorder.record_http_outcome(metric_status);
                    self.recorder
                        .record_run_total_attempts(metric_status, attempt_no);
                    return Ok(http_resp);
                }
                Outcome::TerminalErr(err) => {
                    warn!(attempt = attempt_no, elapsed_ms, error = %err, "terminal");
                    self.breaker.record_failure();
                    self.recorder.record_http_outcome(metric_status);
                    self.recorder
                        .record_run_total_attempts(metric_status, attempt_no);
                    return Err(err);
                }
                Outcome::TransientErr(err) => {
                    debug!(attempt = attempt_no, elapsed_ms, error = %err, "transient transport");
                    last_transient = Some(LastTransient::Transport(err));
                    if probe {
                        break;
                    }
                    if let Some(cap) = RETRY_BACKOFF_CAPS_MS.get(attempt_idx) {
                        let slept_ms = jitter_sleep(*cap).await;
                        self.recorder
                            .record_retry_backoff_sleep(attempt_tag, slept_ms);
                    }
                }
                Outcome::TransientStatus(http_resp) => {
                    debug!(attempt = attempt_no, elapsed_ms, status = http_resp.status, "transient status");
                    last_transient = Some(LastTransient::Status(http_resp));
                    if probe {
                        break;
                    }
                    if let Some(cap) = RETRY_BACKOFF_CAPS_MS.get(attempt_idx) {
                        let slept_ms = jitter_sleep(*cap).await;
                        self.recorder
                            .record_retry_backoff_sleep(attempt_tag, slept_ms);
                    }
                }
            }
        }

        // Exhaustion path. Two cases:
        //   * The most recent transient was a retryable HTTP status
        //     (429/5xx) → return `Ok(HttpResponse{status})` so the
        //     caller can see and decide.
        //   * The most recent transient was a transport failure →
        //     return `Err(HttpError::Transport)`.
        self.breaker.record_failure();
        self.recorder.record_http_outcome(HttpStatus::RetryExhausted);
        self.recorder
            .record_run_total_attempts(HttpStatus::RetryExhausted, attempts_made);
        match last_transient {
            Some(LastTransient::Status(resp)) => Ok(resp),
            Some(LastTransient::Transport(err)) => Err(err),
            None => Err(HttpError::Transport(
                "retry loop exhausted with no error captured".into(),
            )),
        }
    }
}

/// What classify() decided about a single attempt.
enum Outcome {
    /// Final outcome — return Ok(HttpResponse) to the caller. Used
    /// for both 2xx (with body) and 401/403 (auth — we don't retry
    /// auth failures; the consumer interprets them).
    Done(HttpResponse),
    /// Transient transport-layer failure (DNS, timeout, body-read
    /// failure mid-stream). Retry; on exhaustion return as Err.
    TransientErr(HttpError),
    /// Transient HTTP status (429, 5xx). Retry; on exhaustion
    /// return as Ok(HttpResponse{status}) so the caller sees the
    /// final status.
    TransientStatus(HttpResponse),
    /// Terminal transport-layer failure (TLS handshake, terminal
    /// transport classification). No retry; return as Err.
    TerminalErr(HttpError),
}

impl Outcome {
    /// The [`foundation_observability_metrics::HttpStatus`] for this
    /// outcome, for metric-label emission. Bounded set —
    /// see [`foundation_observability_metrics::metric_names`].
    fn metric_status(&self) -> foundation_observability_metrics::HttpStatus {
        use foundation_observability_metrics::HttpStatus as M;
        match self {
            Outcome::Done(resp) => match resp.status {
                s if (200..300).contains(&s) => M::Success,
                401 | 403 => M::Auth,
                429 => M::S429,
                s if (400..500).contains(&s) => M::S4xx,
                s if (500..600).contains(&s) => M::S5xx,
                _ => M::Other,
            },
            Outcome::TransientErr(_) => M::Transport,
            Outcome::TransientStatus(resp) => match resp.status {
                429 => M::S429,
                s if (500..600).contains(&s) => M::S5xx,
                _ => M::Other,
            },
            Outcome::TerminalErr(err) => match err {
                HttpError::Tls(_) => M::Tls,
                HttpError::Transport(_) => M::Transport,
                HttpError::CircuitOpen { .. } => M::CircuitOpen,
                HttpError::Runner(_) => M::Runner,
            },
        }
    }
}

/// Tracks the most recent transient outcome for retry-exhaustion
/// disposition.
enum LastTransient {
    Status(HttpResponse),
    Transport(HttpError),
}

async fn classify(
    resp: Result<reqwest::Response, reqwest::Error>,
    _url: &str,
) -> Outcome {
    match resp {
        Err(e) => {
            let msg = e.to_string();
            if is_tls_error(&e) {
                Outcome::TerminalErr(HttpError::Tls(msg))
            } else if e.is_timeout() || e.is_connect() || e.is_request() {
                Outcome::TransientErr(HttpError::Transport(msg))
            } else {
                Outcome::TerminalErr(HttpError::Transport(msg))
            }
        }
        Ok(r) => {
            let status = r.status().as_u16();
            // Capture headers before consuming the response body.
            let headers: Vec<(String, String)> = r
                .headers()
                .iter()
                .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
                .collect();
            if r.status().is_success() {
                match r.bytes().await {
                    Ok(b) => Outcome::Done(HttpResponse {
                        status,
                        body: b.to_vec(),
                        headers,
                    }),
                    Err(e) => Outcome::TransientErr(HttpError::Transport(format!(
                        "body read: {e}"
                    ))),
                }
            } else if status == 401 || status == 403 {
                // Auth: don't retry, but DO surface as a Done
                // (HttpResponse) so the consumer interprets.
                let body = r.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
                Outcome::Done(HttpResponse { status, body, headers })
            } else if status == 429 || (500..600).contains(&status) {
                let body = r.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
                Outcome::TransientStatus(HttpResponse { status, body, headers })
            } else {
                // Other 4xx — terminal but not an error per se;
                // surface as a Done for the consumer to interpret.
                let body = r.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
                Outcome::Done(HttpResponse { status, body, headers })
            }
        }
    }
}

/// Walk the error chain looking for a rustls error. Returns true if
/// any source in the chain is a `rustls::Error`.
fn is_tls_error(e: &reqwest::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = source {
        if err.downcast_ref::<rustls::Error>().is_some() {
            return true;
        }
        source = err.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation_http_runner::HttpRequest;
    use foundation_observability_metrics::metric_names;

    #[tokio::test]
    async fn jitter_sleep_stays_within_cap() {
        // 5 sleeps with cap 20ms ≤ 500ms wall with OS slop.
        let started = Instant::now();
        let mut slept_values = Vec::with_capacity(5);
        for _ in 0..5 {
            slept_values.push(jitter_sleep(20).await);
        }
        assert!(started.elapsed() < Duration::from_millis(500));
        // Every returned sleep duration must be within the cap.
        for s in slept_values {
            assert!(s <= 20, "jitter_sleep returned {s} > cap 20");
        }
    }

    // The debugging recorder is a process-global, one-shot install.
    // We install it lazily from the first metrics-aware test and
    // keep the Snapshotter handle alive for the lifetime of the
    // process. Other metrics tests (if added later) must share this
    // snapshotter via the same OnceLock — a second install attempt
    // fails with SetRecorderError.
    fn debug_snapshotter() -> &'static metrics_util::debugging::Snapshotter {
        use std::sync::OnceLock;
        static SNAP: OnceLock<metrics_util::debugging::Snapshotter> = OnceLock::new();
        SNAP.get_or_init(|| {
            let rec = metrics_util::debugging::DebuggingRecorder::new();
            let snap = rec.snapshotter();
            let _ = rec.install();
            snap
        })
    }

    #[tokio::test]
    async fn metrics_emitted_on_breaker_and_attempt() {
        // Moved from discover-storage in Phase 5.3b.1a-full.3d.3.
        // The foundation runner is auth-decoupled; previously this
        // test seeded `AO_TEST_CREDS=u:p` so creds::resolve succeeded.
        // The foundation runner doesn't touch creds — auth is applied
        // by wrappers — so this test exercises the pure transport
        // path directly.
        let snap = debug_snapshotter();

        // TEST-NET-1 — will fail with a transport error quickly.
        // threshold=1 so the first terminal triggers the breaker,
        // but the point of this test is just metric emission, not
        // breaker behaviour.
        let runner = ReqwestRunner::with_breaker(
            "192.0.2.1",
            None,
            1,
            Duration::from_secs(60),
        )
        .expect("runner build");

        let req = HttpRequest::get("/api/cluster");
        let _ = tokio::time::timeout(Duration::from_secs(35), runner.run(&req)).await;

        let snapshot = snap.snapshot().into_vec();
        let names: Vec<String> = snapshot
            .iter()
            .map(|(ck, _, _, _)| ck.key().name().to_string())
            .collect();

        assert!(
            names.iter().any(|n| n == metric_names::BREAKER_EVENTS),
            "expected BREAKER_EVENTS counter in snapshot; got {names:?}",
        );
        assert!(
            names.iter().any(|n| n == metric_names::HTTP_OUTCOMES)
                || names.iter().any(|n| n == metric_names::HTTP_ATTEMPTS),
            "expected HTTP_OUTCOMES or HTTP_ATTEMPTS in snapshot; got {names:?}",
        );

        // Every BREAKER_EVENTS emission must carry a `source` label.
        // `ReqwestRunner::with_breaker` goes through the public
        // constructor path which labels its breaker as "default".
        let breaker_sources: Vec<String> = snapshot
            .iter()
            .filter(|(ck, _, _, _)| ck.key().name() == metric_names::BREAKER_EVENTS)
            .flat_map(|(ck, _, _, _)| {
                ck.key()
                    .labels()
                    .filter(|l| l.key() == "source")
                    .map(|l| l.value().to_string())
                    .collect::<Vec<_>>()
            })
            .collect();
        assert!(
            !breaker_sources.is_empty(),
            "expected at least one `source` label on BREAKER_EVENTS; got none",
        );
        for src in &breaker_sources {
            assert!(
                matches!(src.as_str(), "override" | "global" | "default"),
                "unexpected source label value: {src:?}",
            );
        }
        assert!(
            breaker_sources.iter().any(|s| s == "default"),
            "expected at least one BREAKER_EVENTS with source=default from with_breaker path; got {breaker_sources:?}",
        );

        // If HTTP_ATTEMPTS landed at all, at least one attempt label
        // must be present, and every one must be in the bounded set.
        let attempt_labels: Vec<String> = snapshot
            .iter()
            .filter(|(ck, _, _, _)| ck.key().name() == metric_names::HTTP_ATTEMPTS)
            .flat_map(|(ck, _, _, _)| {
                ck.key()
                    .labels()
                    .filter(|l| l.key() == "attempt")
                    .map(|l| l.value().to_string())
                    .collect::<Vec<_>>()
            })
            .collect();
        if names.iter().any(|n| n == metric_names::HTTP_ATTEMPTS) {
            assert!(
                !attempt_labels.is_empty(),
                "HTTP_ATTEMPTS present without `attempt` label — regression",
            );
            for a in &attempt_labels {
                assert!(
                    matches!(a.as_str(), "1" | "2" | "3" | "4"),
                    "unexpected attempt label value: {a:?}",
                );
            }
        }

        // RUN_TOTAL_ATTEMPTS carries `status` drawn from a bounded
        // set. Validate *if present*.
        let run_total_statuses: Vec<String> = snapshot
            .iter()
            .filter(|(ck, _, _, _)| ck.key().name() == metric_names::RUN_TOTAL_ATTEMPTS)
            .flat_map(|(ck, _, _, _)| {
                ck.key()
                    .labels()
                    .filter(|l| l.key() == "status")
                    .map(|l| l.value().to_string())
                    .collect::<Vec<_>>()
            })
            .collect();
        for s in &run_total_statuses {
            assert!(
                matches!(
                    s.as_str(),
                    "success"
                        | "auth"
                        | "transport"
                        | "tls"
                        | "2xx"
                        | "4xx"
                        | "5xx"
                        | "429"
                        | "retry_exhausted"
                        | "circuit_open"
                        | "http"
                        | "schema"
                        | "runner"
                        | "other"
                ),
                "unexpected RUN_TOTAL_ATTEMPTS status label: {s:?}",
            );
        }
    }
}
