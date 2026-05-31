//! Per-host circuit breaker for the ONTAP real-HTTP path.
//!
//! Three-state machine:
//!
//! * **Closed** — normal operation; every `run()` attempts the request.
//!   Consecutive terminal failures (or retry-loop exhaustions) increment
//!   a counter; reaching [`BreakerConfig::failure_threshold`]
//!   transitions to `Open`.
//! * **Open** — every `run()` short-circuits with
//!   `CircuitOpen` error (caller-defined) until
//!   [`BreakerConfig::cooldown`] has elapsed, then transitions
//!   to `HalfOpen`.
//! * **HalfOpen** — a single probe request is permitted. On success the
//!   breaker closes; on failure it re-opens with a fresh cooldown.
//!
//! State is held in an `AtomicU8` + `AtomicU64` pair so the breaker
//! is lock-free on the hot path. Configuration values are hardcoded
//! defaults (see [`BreakerConfig::default`]) for Phase 3.5;
//! a `StorageConfig` surface is deferred until a consumer needs it.
//!
//! Feature-gated behind `real-http` because the only caller is
//! the reqwest runner.

#![forbid(unsafe_code)]


use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// Breaker state, encoded in an `AtomicU8`.
const STATE_CLOSED: u8 = 0;
const STATE_OPEN: u8 = 1;
const STATE_HALF_OPEN: u8 = 2;

/// Tunables for the per-host circuit breaker.
///
/// Surfaced publicly via the caller-provided `StorageConfig::breaker` (or equivalent); when
/// `StorageConfig::breaker` is `None` each host receives a breaker
/// built from [`BreakerConfig::default`] (5 consecutive terminal
/// failures, 30 s cooldown).
///
/// Per-host tuning (different thresholds for different hosts in the
/// same fleet) is deliberately out of scope — the registry uses a
/// first-config-wins policy, so tuning a running fleet requires
/// restart.
#[derive(Debug, Clone)]
pub struct BreakerConfig {
    /// Consecutive terminal failures that trip the breaker.
    pub failure_threshold: u32,
    /// How long the breaker stays `Open` before probing.
    pub cooldown: Duration,
}

impl Default for BreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: 5,
            cooldown: Duration::from_secs(30),
        }
    }
}

/// Outcome of [`CircuitBreaker::try_acquire`].
pub(crate) enum Admission {
    /// Request may proceed normally (breaker is Closed).
    Allow,
    /// Request may proceed as a single probe (breaker is HalfOpen).
    /// Only one such probe is in flight at a time.
    Probe,
    /// Request is rejected; breaker is Open. Carries remaining cooldown
    /// seconds for diagnostic reporting.
    Reject { cooldown_secs: u64 },
}

pub struct CircuitBreaker {
    cfg: BreakerConfig,
    /// Origin for `opened_at_ms` timing. Shared across the breaker's
    /// lifetime so millis fit in u64 without wraparound concerns.
    epoch: Instant,
    state: AtomicU8,
    /// Consecutive failures while Closed; reset to 0 on any success.
    consecutive_failures: AtomicU32,
    /// Millisecond timestamp (relative to `epoch`) when the breaker
    /// transitioned to Open. Only meaningful when `state == Open`.
    opened_at_ms: AtomicU64,
    /// Set to 1 while a HalfOpen probe is in flight to prevent a
    /// second probe from leaking through. Reset on probe completion.
    probe_inflight: AtomicU8,
}

impl CircuitBreaker {
    pub fn new(cfg: BreakerConfig) -> Self {
        Self {
            cfg,
            epoch: Instant::now(),
            state: AtomicU8::new(STATE_CLOSED),
            consecutive_failures: AtomicU32::new(0),
            opened_at_ms: AtomicU64::new(0),
            probe_inflight: AtomicU8::new(0),
        }
    }

    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    /// Check whether a request may proceed. Must be paired with
    /// [`Self::record_success`] or [`Self::record_failure`].
    pub(crate) fn try_acquire(&self) -> Admission {
        match self.state.load(Ordering::Acquire) {
            STATE_CLOSED => Admission::Allow,
            STATE_OPEN => {
                let opened_at = self.opened_at_ms.load(Ordering::Acquire);
                let elapsed_ms = self.now_ms().saturating_sub(opened_at);
                let cooldown_ms = self.cfg.cooldown.as_millis() as u64;
                if elapsed_ms >= cooldown_ms {
                    // Attempt to transition Open → HalfOpen. Only one
                    // caller wins the CAS; others keep seeing Open
                    // until this probe completes.
                    if self
                        .state
                        .compare_exchange(
                            STATE_OPEN,
                            STATE_HALF_OPEN,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        self.probe_inflight.store(1, Ordering::Release);
                        Admission::Probe
                    } else {
                        // Lost the race; re-check state.
                        match self.state.load(Ordering::Acquire) {
                            STATE_HALF_OPEN => Admission::Reject {
                                cooldown_secs: 0, // probe in flight
                            },
                            STATE_CLOSED => Admission::Allow,
                            _ => Admission::Reject {
                                cooldown_secs: self
                                    .cfg
                                    .cooldown
                                    .as_secs()
                                    .saturating_sub(elapsed_ms / 1_000),
                            },
                        }
                    }
                } else {
                    Admission::Reject {
                        cooldown_secs: (cooldown_ms - elapsed_ms).div_ceil(1_000),
                    }
                }
            }
            STATE_HALF_OPEN => {
                // A probe is in flight; reject further concurrent work.
                Admission::Reject { cooldown_secs: 0 }
            }
            _ => Admission::Allow, // unreachable — defensive.
        }
    }

    pub(crate) fn record_success(&self) {
        self.consecutive_failures.store(0, Ordering::Release);
        // Any non-Closed state collapses to Closed on success.
        self.state.store(STATE_CLOSED, Ordering::Release);
        self.probe_inflight.store(0, Ordering::Release);
    }

    /// Record a failure. Trips the breaker if the threshold is reached
    /// from the Closed state, or re-opens from HalfOpen with a fresh
    /// cooldown.
    pub(crate) fn record_failure(&self) {
        match self.state.load(Ordering::Acquire) {
            STATE_CLOSED => {
                let n = self.consecutive_failures.fetch_add(1, Ordering::AcqRel) + 1;
                if n >= self.cfg.failure_threshold {
                    self.open_now();
                }
            }
            STATE_HALF_OPEN => {
                // Probe failed — re-open with fresh cooldown.
                self.open_now();
            }
            _ => { /* already Open — nothing to do */ }
        }
        self.probe_inflight.store(0, Ordering::Release);
    }

    fn open_now(&self) {
        self.opened_at_ms.store(self.now_ms(), Ordering::Release);
        self.state.store(STATE_OPEN, Ordering::Release);
    }

    #[cfg(test)]
    fn state_for_test(&self) -> u8 {
        self.state.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fast_cfg() -> BreakerConfig {
        BreakerConfig {
            failure_threshold: 3,
            cooldown: Duration::from_millis(50),
        }
    }

    #[test]
    fn closed_allows_until_threshold() {
        let cb = CircuitBreaker::new(fast_cfg());
        for _ in 0..2 {
            assert!(matches!(cb.try_acquire(), Admission::Allow));
            cb.record_failure();
        }
        // Still Closed on the 3rd attempt (not yet at threshold on acquire).
        assert!(matches!(cb.try_acquire(), Admission::Allow));
        cb.record_failure(); // this one trips it
        assert_eq!(cb.state_for_test(), STATE_OPEN);
        // Next acquire is rejected.
        assert!(matches!(
            cb.try_acquire(),
            Admission::Reject { .. }
        ));
    }

    #[test]
    fn success_resets_failure_count() {
        let cb = CircuitBreaker::new(fast_cfg());
        for _ in 0..2 {
            let _ = cb.try_acquire();
            cb.record_failure();
        }
        let _ = cb.try_acquire();
        cb.record_success();
        // Now we can fail twice more without tripping.
        for _ in 0..2 {
            assert!(matches!(cb.try_acquire(), Admission::Allow));
            cb.record_failure();
        }
        assert_eq!(cb.state_for_test(), STATE_CLOSED);
    }

    #[test]
    fn open_half_open_closed_cycle() {
        let cb = CircuitBreaker::new(fast_cfg());
        for _ in 0..3 {
            let _ = cb.try_acquire();
            cb.record_failure();
        }
        assert_eq!(cb.state_for_test(), STATE_OPEN);

        // Wait past cooldown.
        std::thread::sleep(Duration::from_millis(60));

        // First acquire should probe.
        assert!(matches!(cb.try_acquire(), Admission::Probe));
        assert_eq!(cb.state_for_test(), STATE_HALF_OPEN);

        // Second concurrent acquire must be rejected.
        assert!(matches!(cb.try_acquire(), Admission::Reject { .. }));

        // Probe succeeds → Closed.
        cb.record_success();
        assert_eq!(cb.state_for_test(), STATE_CLOSED);
        assert!(matches!(cb.try_acquire(), Admission::Allow));
    }

    #[test]
    fn half_open_failure_reopens() {
        let cb = CircuitBreaker::new(fast_cfg());
        for _ in 0..3 {
            let _ = cb.try_acquire();
            cb.record_failure();
        }
        std::thread::sleep(Duration::from_millis(60));
        assert!(matches!(cb.try_acquire(), Admission::Probe));
        cb.record_failure();
        assert_eq!(cb.state_for_test(), STATE_OPEN);
    }

    #[test]
    fn reject_reports_remaining_cooldown() {
        let cb = CircuitBreaker::new(BreakerConfig {
            failure_threshold: 1,
            cooldown: Duration::from_secs(30),
        });
        let _ = cb.try_acquire();
        cb.record_failure();
        match cb.try_acquire() {
            Admission::Reject { cooldown_secs } => {
                assert!(cooldown_secs > 0 && cooldown_secs <= 30);
            }
            other => panic!("expected Reject, got something else: matches Probe={}, Allow={}",
                matches!(other, Admission::Probe),
                matches!(other, Admission::Allow),
            ),
        }
    }
}
