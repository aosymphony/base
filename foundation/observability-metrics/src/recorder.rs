//! `RunnerRecorder` — per-runner metric emission helper.
//!
//! Encapsulates the per-runner state (`host`, `source`) that every
//! emission site needs to stamp on its metric labels, and exposes
//! one method per emission site in `discover-storage`'s retry
//! loop. This lets consumers emit metrics without handling the
//! `metrics::counter!` / `metrics::histogram!` macros or the
//! metric-name constants directly — passing typed enums
//! ([`crate::BreakerSource`], [`crate::HttpStatus`],
//! [`crate::Attempt`]) instead of `&'static str` literals.
//!
//! # Per-runner vs stateless emission
//!
//! Most emissions happen inside the runner's `run()` body and share
//! a host + source. Those go through [`RunnerRecorder`] — one
//! instance per [`crate::metric_names`] runner, cheaply cloneable.
//!
//! One emission (`BREAKER_EVENTS{state="replaced"}`) fires from the
//! registry-swap path **before** a runner is built, so there's no
//! `RunnerRecorder` yet. That one uses the stateless free function
//! [`record_breaker_replaced`].
//!
//! # Feature gating
//!
//! No feature gate. `metrics::counter!` / `metrics::histogram!`
//! expand to no-ops when no global recorder is installed, so the
//! recorder is safe to call unconditionally. Callers who want
//! actual scraping install a recorder via [`crate::prom_exporter`]
//! (under the `prometheus-exporter` feature) or via a
//! user-provided implementation of the `metrics::Recorder` trait.
//!
//! # Phase 3.10c note
//!
//! This crate's consumers (notably `discover-storage`) do not
//! yet call into `RunnerRecorder`; the migration of existing
//! emission sites lands in Phase 3.10d. Tests in this module drive
//! the recorder directly against `metrics_util`'s
//! `DebuggingRecorder` so the emission semantics are locked in
//! before the migration.

use std::time::Duration;

use crate::labels::{Attempt, BreakerSource, HttpStatus};
use crate::metric_names;

/// Per-runner emission helper.
///
/// Holds the host label (a per-runner `String`) and the source tier
/// ([`BreakerSource`]) that every emission out of a given runner
/// stamps onto its labels. Cheap to clone: `String` + `Copy`.
#[derive(Debug, Clone)]
pub struct RunnerRecorder {
    host: String,
    source: BreakerSource,
}

impl RunnerRecorder {
    /// Construct a recorder for a given host + source tier.
    pub fn new(host: impl Into<String>, source: BreakerSource) -> Self {
        Self { host: host.into(), source }
    }

    /// The host label value this recorder stamps on every emission.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The breaker-source tier this recorder stamps on every
    /// `source`-labeled emission.
    pub fn source(&self) -> BreakerSource {
        self.source
    }

    // ------------------------------------------------------------
    // Breaker-admission events (one per `run()` admission).
    // ------------------------------------------------------------

    /// `BREAKER_EVENTS{state="allow", source, host}` — breaker
    /// closed, request proceeds without short-circuiting.
    pub fn record_breaker_allow(&self) {
        metrics::counter!(
            metric_names::BREAKER_EVENTS,
            "host" => self.host.clone(),
            "state" => "allow",
            "source" => self.source.as_label(),
        )
        .increment(1);
    }

    /// `BREAKER_EVENTS{state="probe", source, host}` — breaker
    /// half-open, single probe admitted.
    pub fn record_breaker_probe(&self) {
        metrics::counter!(
            metric_names::BREAKER_EVENTS,
            "host" => self.host.clone(),
            "state" => "probe",
            "source" => self.source.as_label(),
        )
        .increment(1);
    }

    /// `BREAKER_EVENTS{state="short_circuit", source, host}` —
    /// breaker open, request rejected without a network call.
    pub fn record_breaker_short_circuit(&self) {
        metrics::counter!(
            metric_names::BREAKER_EVENTS,
            "host" => self.host.clone(),
            "state" => "short_circuit",
            "source" => self.source.as_label(),
        )
        .increment(1);
    }

    // ------------------------------------------------------------
    // HTTP outcome / attempt counters + histograms.
    // ------------------------------------------------------------

    /// `HTTP_OUTCOMES{status, host}` — one emission per `run()`
    /// call's terminal outcome.
    pub fn record_http_outcome(&self, status: HttpStatus) {
        metrics::counter!(
            metric_names::HTTP_OUTCOMES,
            "host" => self.host.clone(),
            "status" => status.as_label(),
        )
        .increment(1);
    }

    /// Both `HTTP_ATTEMPTS{status, attempt, host}` counter and
    /// `HTTP_ATTEMPT_ELAPSED_MS{status, attempt, host}` histogram —
    /// they always fire together for a given HTTP attempt with
    /// shared labels.
    pub fn record_http_attempt_ms(
        &self,
        status: HttpStatus,
        attempt: Attempt,
        elapsed_ms: f64,
    ) {
        metrics::counter!(
            metric_names::HTTP_ATTEMPTS,
            "host" => self.host.clone(),
            "status" => status.as_label(),
            "attempt" => attempt.as_label(),
        )
        .increment(1);
        metrics::histogram!(
            metric_names::HTTP_ATTEMPT_ELAPSED_MS,
            "host" => self.host.clone(),
            "status" => status.as_label(),
            "attempt" => attempt.as_label(),
        )
        .record(elapsed_ms);
    }

    /// [`Duration`]-taking wrapper around [`Self::record_http_attempt_ms`].
    /// Converts via `as_secs_f64() * 1000.0` to preserve
    /// sub-millisecond precision (same as the pre-3.10 call-site
    /// form `elapsed.as_millis() as u64` would not).
    pub fn record_http_attempt(
        &self,
        status: HttpStatus,
        attempt: Attempt,
        elapsed: Duration,
    ) {
        let elapsed_ms = elapsed.as_secs_f64() * 1_000.0;
        self.record_http_attempt_ms(status, attempt, elapsed_ms);
    }

    // ------------------------------------------------------------
    // Retry-loop histograms.
    // ------------------------------------------------------------

    /// `RETRY_BACKOFF_SLEEP_MS{attempt, source, host}` — the
    /// actual jittered backoff sleep duration in ms. Emitted once
    /// per transient-retry branch.
    pub fn record_retry_backoff_sleep(&self, attempt: Attempt, slept_ms: u64) {
        metrics::histogram!(
            metric_names::RETRY_BACKOFF_SLEEP_MS,
            "host" => self.host.clone(),
            "source" => self.source.as_label(),
            "attempt" => attempt.as_label(),
        )
        .record(slept_ms as f64);
    }

    /// `RUN_TOTAL_ATTEMPTS{status, source, host}` — one emission
    /// per `run()` call. `attempts = 0` for short-circuit paths
    /// (circuit-open, auth failure); `1..=4` otherwise.
    pub fn record_run_total_attempts(&self, status: HttpStatus, attempts: u32) {
        metrics::histogram!(
            metric_names::RUN_TOTAL_ATTEMPTS,
            "host" => self.host.clone(),
            "source" => self.source.as_label(),
            "status" => status.as_label(),
        )
        .record(attempts as f64);
    }
}

// ---------------------------------------------------------------
// Stateless emission.
// ---------------------------------------------------------------

/// `BREAKER_EVENTS{state="replaced", source, host}` — fires from
/// the registry-swap path in `StorageDiscoverer::build_default_runner`
/// when `ReplacePolicy::AlwaysReplace` actually replaces an
/// existing breaker. Free function rather than a [`RunnerRecorder`]
/// method because the runner is not yet built at this point.
pub fn record_breaker_replaced(host: &str, source: BreakerSource) {
    metrics::counter!(
        metric_names::BREAKER_EVENTS,
        "host" => host.to_string(),
        "state" => "replaced",
        "source" => source.as_label(),
    )
    .increment(1);
}

#[cfg(test)]
mod tests {
    //! The runtime recorder tests live in `tests/recorder.rs` as an
    //! integration test binary rather than here. Lib-level tests
    //! inside this module hit a puzzling setup where
    //! `DebuggingRecorder::install()` returns `Ok` but subsequent
    //! snapshots are empty — the same code works fine in an
    //! integration-test binary and in a standalone `cargo run`
    //! probe. Rather than chase the difference, we follow the same
    //! pattern the `prom_exporter` tests use (Phase 3.8): own test
    //! binary, own process, own global recorder slot.

    // No tests here — see `tests/recorder.rs`.
}
