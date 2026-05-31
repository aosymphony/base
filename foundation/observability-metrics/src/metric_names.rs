//! Metric-name constants emitted on the ONTAP real-HTTP path.
//!
//! All names use underscores (not dots) — the `metrics` crate's
//! Prometheus exporter mangles dots, underscores are the safe
//! default across exporters.
//!
//! **Labels:** every metric carries a `host` label (cluster
//! management LIF hostname). `HTTP_ATTEMPTS`,
//! `HTTP_ATTEMPT_ELAPSED_MS`, and `HTTP_OUTCOMES` additionally
//! carry a `status` label drawn from the bounded set `"success"`,
//! `"auth"`, `"transport"`, `"tls"`, `"2xx"`, `"4xx"`, `"5xx"`,
//! `"429"`, `"retry_exhausted"`, `"circuit_open"`, `"http"`,
//! `"schema"`, `"runner"`, `"other"`.
//!
//! **Attempt labels.** `HTTP_ATTEMPTS` and `HTTP_ATTEMPT_ELAPSED_MS`
//! carry an `attempt` label with bounded values `"1"`, `"2"`, `"3"`,
//! `"4"` (initial attempt + up to three retries). `RETRY_BACKOFF_SLEEP_MS`
//! carries `attempt` with values `"1"`, `"2"`, `"3"` (the retry number
//! about to happen after the backoff sleep). These let operators ask
//! "what fraction of work makes it to attempt N" and "how deep does
//! the retry loop go under load".
//!
//! **Source labels.** `BREAKER_EVENTS`, `RETRY_BACKOFF_SLEEP_MS`, and
//! `RUN_TOTAL_ATTEMPTS` carry a `source` label drawn from
//! `"override"`, `"global"`, `"default"` identifying which
//! `StorageConfig` tier (per-host override map, global setting,
//! or compile-time default) supplied the breaker config when the
//! runner was built. `BREAKER_EVENTS` further carries a `state`
//! label drawn from `"allow"`, `"probe"`, `"short_circuit"`,
//! `"replaced"`.
//!
//! **Cardinality.** No `path` label is emitted — ONTAP pagination
//! URLs would cardinality-explode a TSDB. The `attempt` label adds
//! 4× to `HTTP_ATTEMPTS`/`HTTP_ATTEMPT_ELAPSED_MS` and 3× to
//! `RETRY_BACKOFF_SLEEP_MS`; combined with host (bounded by fleet
//! size, low hundreds in practice) and status (14 values), a
//! 500-host fleet lands at ~28,000 series for `HTTP_ATTEMPTS`,
//! well within Prometheus single-node limits.
//!
//! **Typed label enums.** For compile-time-checked label values,
//! see [`crate::labels`] — [`crate::BreakerState`],
//! [`crate::BreakerSource`], [`crate::HttpStatus`], and
//! [`crate::Attempt`] each expose an `as_label()` method returning
//! the `&'static str` that the `metrics` crate sees.

/// Counter: number of HTTP attempts made by the runner.
/// Labels: `host`, `status`, `attempt`.
pub const HTTP_ATTEMPTS: &str = "ao_discover_storage_ontap_http_attempts";
/// Histogram: wall-clock duration of each HTTP attempt, ms.
/// Labels: `host`, `status`, `attempt`.
pub const HTTP_ATTEMPT_ELAPSED_MS: &str =
    "ao_discover_storage_ontap_http_attempt_elapsed_ms";
/// Counter: terminal outcomes of a `run()` call (one per call).
/// Labels: `host`, `status`.
pub const HTTP_OUTCOMES: &str = "ao_discover_storage_ontap_http_outcomes";
/// Counter: breaker admission decisions and registry swaps.
/// Labels: `host`, `state`, `source`.
pub const BREAKER_EVENTS: &str = "ao_discover_storage_ontap_breaker_events";
/// Histogram: actual (jittered) retry backoff sleep duration, ms.
/// Emitted once per transient-retry branch. Labels: `host`,
/// `source`, `attempt` (the retry number about to execute,
/// `"1"` | `"2"` | `"3"`). Records the *actual* jittered sleep
/// value, not the cap.
pub const RETRY_BACKOFF_SLEEP_MS: &str =
    "ao_discover_storage_ontap_retry_backoff_sleep_ms";
/// Histogram: total attempts a `run()` call performed before
/// terminating. Emitted exactly once per `run()`. Labels:
/// `host`, `source`, `status` (same bounded set as
/// `HTTP_OUTCOMES`). Values: `0` for circuit-open short-circuit
/// (no attempts made); `1..=4` otherwise. Lets operators ask
/// "P99 attempts to success" and "attempt distribution on
/// terminal errors".
pub const RUN_TOTAL_ATTEMPTS: &str =
    "ao_discover_storage_ontap_run_total_attempts";

/// Static table of `attempt` label values. Indexed by `attempt_idx`
/// (0..=3 for attempt numbers 1..=4). Pre-allocated `&'static str`s
/// so label emission is zero-alloc.
pub const ATTEMPT_LABELS: [&str; 4] = ["1", "2", "3", "4"];
