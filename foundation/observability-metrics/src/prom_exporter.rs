//! Prometheus exporter wiring for ONTAP-path metrics.
//!
//! This module is compiled only with the `prometheus-exporter`
//! feature flag. It exposes two **explicit-call** entry points for
//! installing a Prometheus-backed [`metrics`] recorder; nothing in
//! this crate auto-installs anything. The choice of *whether* and
//! *when* to expose metrics belongs to the consumer (a binary, a
//! service harness, an integration test).
//!
//! # Two install modes
//!
//! * [`install_http_listener`] — convenience for self-contained
//!   deployments. Spawns a tokio task on the current runtime that
//!   serves `/metrics` on the supplied address. **Must be called
//!   from inside a tokio runtime context** (i.e. from a function
//!   already running on a tokio executor; `#[tokio::main]` is fine).
//!   Returns once the listener is bound.
//!
//! * [`install_recorder_with_handle`] — for embedding inside an
//!   existing service that already has its own HTTP surface (axum,
//!   actix, etc.). Installs the recorder and returns a
//!   [`PrometheusHandle`]; the consumer wires `handle.render()` into
//!   their own `/metrics` route. No tokio runtime requirement.
//!
//! # Recorder install is process-global and one-shot
//!
//! Both entry points call into the `metrics` crate's global recorder
//! slot, which can be set exactly once per process lifetime.
//! Subsequent install attempts (including those from a
//! [`metrics_util::debugging::DebuggingRecorder`] in tests) fail
//! with [`BuildError::FailedToSetGlobalRecorder`]. Callers that
//! need to combine a debugging recorder with the Prometheus exporter
//! in the same process are out of luck — pick one or the other, or
//! split the work across separate processes (cargo's integration
//! test runner gives each `tests/*.rs` file its own process, which
//! is the standard escape hatch).
//!
//! # What a scrape will see
//!
//! Once installed, a scrape (or `handle.render()` call) returns
//! Prometheus exposition text containing the six metrics defined in
//! [`crate::metric_names`]:
//!
//! * `ao_discover_storage_ontap_http_attempts` (counter)
//! * `ao_discover_storage_ontap_http_attempt_elapsed_ms` (histogram)
//! * `ao_discover_storage_ontap_http_outcomes` (counter)
//! * `ao_discover_storage_ontap_breaker_events` (counter)
//! * `ao_discover_storage_ontap_retry_backoff_sleep_ms` (histogram)
//! * `ao_discover_storage_ontap_run_total_attempts` (histogram)
//!
//! Plus their bounded label sets (`host`, `status`, `state`,
//! `source` — see the module rustdoc on `metric_names` for the full
//! enumeration). No metric is emitted until a runner actually issues
//! a request, so an immediately-scraped `/metrics` will be sparse.
//!
//! # What's *not* here
//!
//! * Push-gateway support — out of scope; would require enabling the
//!   `push-gateway` feature on the upstream crate.
//! * OTLP exporter — separate ecosystem.
//! * Runtime exporter reconfiguration — recorder install is
//!   one-shot, see above.
//! * Binding into any specific binary — that's a consumer concern.

#![forbid(unsafe_code)]
#![cfg(feature = "prometheus-exporter")]

use std::net::SocketAddr;

pub use metrics_exporter_prometheus::{BuildError, PrometheusHandle};
use metrics_exporter_prometheus::PrometheusBuilder;

/// Install the Prometheus recorder and spawn an HTTP listener on
/// `addr` that serves the standard `/metrics` exposition endpoint.
///
/// Must be called from inside a tokio runtime context. Returns once
/// the listener is bound (the serving task continues in the
/// background). On a port-bind failure or recorder-conflict, returns
/// the upstream [`BuildError`] unchanged.
///
/// # Errors
///
/// * [`BuildError::FailedToSetGlobalRecorder`] — another recorder
///   has already been installed in this process.
/// * [`BuildError::FailedToCreateHTTPListener`] — port bind failed
///   (address in use, permissions, etc.).
/// * Other [`BuildError`] variants per the upstream crate.
pub fn install_http_listener(addr: SocketAddr) -> Result<(), BuildError> {
    PrometheusBuilder::new()
        .with_http_listener(addr)
        .install()
}

/// Install the Prometheus recorder without an HTTP listener and
/// return a [`PrometheusHandle`]. The consumer is responsible for
/// wiring `handle.render()` into their own HTTP surface (axum,
/// actix, hyper, etc.).
///
/// No tokio runtime is required at install time. The handle is
/// `Clone` and cheap to copy.
///
/// # Errors
///
/// * [`BuildError::FailedToSetGlobalRecorder`] — another recorder
///   has already been installed in this process.
pub fn install_recorder_with_handle() -> Result<PrometheusHandle, BuildError> {
    PrometheusBuilder::new().install_recorder()
}
