//! Typed enums for metric-label values.
//!
//! Every label on a metric emitted by this crate's consumers has a
//! **bounded** value set — documented in
//! [`crate::metric_names`]'s module rustdoc. This module makes
//! those sets first-class Rust types so callers passing metric
//! labels get compile-time checking instead of relying on spelling
//! `&'static str` literals correctly.
//!
//! Each enum exposes an `as_label()` method returning the exact
//! `&'static str` the `metrics` crate sees. Round-trip tests below
//! verify every variant against the string form documented in
//! `metric_names`.
//!
//! # Relationship to `metric_names`
//!
//! * [`BreakerState`] → the `state` label on
//!   [`crate::metric_names::BREAKER_EVENTS`].
//! * [`BreakerSource`] → the `source` label on
//!   [`crate::metric_names::BREAKER_EVENTS`],
//!   [`crate::metric_names::RETRY_BACKOFF_SLEEP_MS`], and
//!   [`crate::metric_names::RUN_TOTAL_ATTEMPTS`].
//! * [`HttpStatus`] → the `status` label on
//!   [`crate::metric_names::HTTP_ATTEMPTS`],
//!   [`crate::metric_names::HTTP_ATTEMPT_ELAPSED_MS`],
//!   [`crate::metric_names::HTTP_OUTCOMES`], and
//!   [`crate::metric_names::RUN_TOTAL_ATTEMPTS`].
//! * [`Attempt`] → the `attempt` label on
//!   [`crate::metric_names::HTTP_ATTEMPTS`],
//!   [`crate::metric_names::HTTP_ATTEMPT_ELAPSED_MS`], and
//!   [`crate::metric_names::RETRY_BACKOFF_SLEEP_MS`].
//!
//! # Phase 3.10b note
//!
//! These enums land as pure additions. Consumers (notably
//! `discover-storage`) continue using `&'static str` literals at
//! emission sites for the moment. The migration to
//! recorder-mediated, enum-typed emission lands in Phase 3.10c/d.

use crate::metric_names::ATTEMPT_LABELS;

/// Values of the `state` label on
/// [`crate::metric_names::BREAKER_EVENTS`].
///
/// Variants correspond one-to-one with the breaker runtime events
/// emitted from `discover-storage`'s retry loop:
///
/// * [`BreakerState::Allow`] — breaker closed, request proceeds.
/// * [`BreakerState::Probe`] — breaker half-open, single probe.
/// * [`BreakerState::ShortCircuit`] — breaker open, request rejected
///   without a network call.
/// * [`BreakerState::Replaced`] — registry swapped the breaker under
///   `ReplacePolicy::AlwaysReplace` (Phase 3.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BreakerState {
    Allow,
    Probe,
    ShortCircuit,
    Replaced,
}

impl BreakerState {
    /// The `&'static str` this variant emits as a metric label.
    pub const fn as_label(self) -> &'static str {
        match self {
            BreakerState::Allow => "allow",
            BreakerState::Probe => "probe",
            BreakerState::ShortCircuit => "short_circuit",
            BreakerState::Replaced => "replaced",
        }
    }
}

/// Values of the `source` label indicating which `StorageConfig`
/// tier (per-host override map / global setting / compile-time
/// default) supplied the breaker config when the runner was built.
///
/// See Phase 3.7 documentation for the tier-resolution precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BreakerSource {
    Override,
    Global,
    Default,
}

impl BreakerSource {
    /// The `&'static str` this variant emits as a metric label.
    pub const fn as_label(self) -> &'static str {
        match self {
            BreakerSource::Override => "override",
            BreakerSource::Global => "global",
            BreakerSource::Default => "default",
        }
    }
}

/// Values of the `status` label on HTTP-attempt / HTTP-outcome
/// metrics.
///
/// The bounded set covers (a) success, (b) creds/auth failure, (c)
/// transport/TLS failures surfaced by reqwest, (d) HTTP status-class
/// buckets (`2xx`, `4xx`, `5xx`, plus the retryable `429`), (e)
/// retry-loop exhaustion, (f) circuit-open short-circuit, and (g)
/// catch-all variants for `OntapError`'s remaining arms
/// (`Http`, `Schema`, `Runner`, `Other`).
///
/// # Variant naming
///
/// Variants that map to snake_case strings use PascalCase
/// equivalents (`RetryExhausted` → `"retry_exhausted"`). Variants
/// that map to numeric-prefixed strings are prefixed `S`
/// (`S2xx` → `"2xx"`) — Rust enum variants cannot start with a
/// digit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HttpStatus {
    Success,
    Auth,
    Transport,
    Tls,
    S2xx,
    S4xx,
    S5xx,
    S429,
    RetryExhausted,
    CircuitOpen,
    Http,
    Schema,
    Runner,
    Other,
}

impl HttpStatus {
    /// The `&'static str` this variant emits as a metric label.
    pub const fn as_label(self) -> &'static str {
        match self {
            HttpStatus::Success => "success",
            HttpStatus::Auth => "auth",
            HttpStatus::Transport => "transport",
            HttpStatus::Tls => "tls",
            HttpStatus::S2xx => "2xx",
            HttpStatus::S4xx => "4xx",
            HttpStatus::S5xx => "5xx",
            HttpStatus::S429 => "429",
            HttpStatus::RetryExhausted => "retry_exhausted",
            HttpStatus::CircuitOpen => "circuit_open",
            HttpStatus::Http => "http",
            HttpStatus::Schema => "schema",
            HttpStatus::Runner => "runner",
            HttpStatus::Other => "other",
        }
    }
}

/// Attempt number on per-attempt metrics.
///
/// The retry loop makes at most 4 attempts (initial + 3 retries),
/// so `Attempt` is a newtype around a bounded 1..=4 `u32`. Construct
/// via the typed constants ([`Attempt::ONE`], [`Attempt::TWO`],
/// [`Attempt::THREE`], [`Attempt::FOUR`]) when the value is known at
/// compile time, or via [`Attempt::new`] when it comes from a loop
/// counter.
///
/// The retry-backoff histogram's `attempt` label only ranges over
/// `1`..=`3` (there's no backoff after the final attempt). Callers
/// emitting that metric use the same [`Attempt`] type; only the
/// first three variants are meaningful there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Attempt(u32);

impl Attempt {
    /// Attempt 1 — the initial request.
    pub const ONE: Attempt = Attempt(1);
    /// Attempt 2 — the first retry.
    pub const TWO: Attempt = Attempt(2);
    /// Attempt 3 — the second retry.
    pub const THREE: Attempt = Attempt(3);
    /// Attempt 4 — the third (final) retry.
    pub const FOUR: Attempt = Attempt(4);

    /// Construct from a runtime value. Returns `None` for values
    /// outside `1..=4`.
    pub const fn new(n: u32) -> Option<Self> {
        match n {
            1..=4 => Some(Attempt(n)),
            _ => None,
        }
    }

    /// The underlying 1-based attempt number.
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// The `&'static str` this variant emits as a metric label.
    /// Indexes [`crate::metric_names::ATTEMPT_LABELS`] — zero-alloc.
    pub const fn as_label(self) -> &'static str {
        ATTEMPT_LABELS[(self.0 - 1) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaker_state_labels_match_documented_strings() {
        assert_eq!(BreakerState::Allow.as_label(), "allow");
        assert_eq!(BreakerState::Probe.as_label(), "probe");
        assert_eq!(BreakerState::ShortCircuit.as_label(), "short_circuit");
        assert_eq!(BreakerState::Replaced.as_label(), "replaced");
    }

    #[test]
    fn breaker_source_labels_match_documented_strings() {
        assert_eq!(BreakerSource::Override.as_label(), "override");
        assert_eq!(BreakerSource::Global.as_label(), "global");
        assert_eq!(BreakerSource::Default.as_label(), "default");
    }

    #[test]
    fn http_status_labels_match_documented_strings() {
        // All 14 variants. Values must match the bounded set
        // documented in `metric_names`'s module rustdoc — if you
        // change either side you must change the other.
        assert_eq!(HttpStatus::Success.as_label(), "success");
        assert_eq!(HttpStatus::Auth.as_label(), "auth");
        assert_eq!(HttpStatus::Transport.as_label(), "transport");
        assert_eq!(HttpStatus::Tls.as_label(), "tls");
        assert_eq!(HttpStatus::S2xx.as_label(), "2xx");
        assert_eq!(HttpStatus::S4xx.as_label(), "4xx");
        assert_eq!(HttpStatus::S5xx.as_label(), "5xx");
        assert_eq!(HttpStatus::S429.as_label(), "429");
        assert_eq!(HttpStatus::RetryExhausted.as_label(), "retry_exhausted");
        assert_eq!(HttpStatus::CircuitOpen.as_label(), "circuit_open");
        assert_eq!(HttpStatus::Http.as_label(), "http");
        assert_eq!(HttpStatus::Schema.as_label(), "schema");
        assert_eq!(HttpStatus::Runner.as_label(), "runner");
        assert_eq!(HttpStatus::Other.as_label(), "other");
    }

    #[test]
    fn attempt_labels_match_attempt_labels_table() {
        assert_eq!(Attempt::ONE.as_label(), "1");
        assert_eq!(Attempt::TWO.as_label(), "2");
        assert_eq!(Attempt::THREE.as_label(), "3");
        assert_eq!(Attempt::FOUR.as_label(), "4");

        assert_eq!(Attempt::ONE.as_u32(), 1);
        assert_eq!(Attempt::FOUR.as_u32(), 4);
    }

    #[test]
    fn attempt_new_bounds_check() {
        assert_eq!(Attempt::new(0), None);
        assert_eq!(Attempt::new(1), Some(Attempt::ONE));
        assert_eq!(Attempt::new(4), Some(Attempt::FOUR));
        assert_eq!(Attempt::new(5), None);
        assert_eq!(Attempt::new(u32::MAX), None);
    }
}
