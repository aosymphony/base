//! # observability-metrics
//!
//! Metrics primitives for the AO Platform:
//!
//! - [`MetricRegistry`] — generic in-process counter/gauge/histogram/summary store
//!   used by code paths that want a snapshot-able view of emissions.
//!   Independent of the `metrics` crate's global recorder.
//! - [`labels`] — typed label-value enums ([`BreakerState`],
//!   [`BreakerSource`], [`HttpStatus`], [`Attempt`]). Each `as_label()`
//!   method returns the exact `&'static str` the `metrics` facade sees.
//! - [`metric_names`] — canonical `&'static str` constants for every
//!   metric this crate's recorders emit. Pinned to the
//!   `ao_discover_storage_ontap_*` namespace.
//! - [`recorder`] — [`RunnerRecorder`] per-runner emission helper that
//!   fires through the `metrics` 0.24 facade. Fire-and-forget: every
//!   `record_*` returns `()`. Plus a stateless [`record_breaker_replaced`]
//!   for the registry-swap path that runs before a runner exists.
//! - [`prom_exporter`] — Prometheus exporter wiring. Only compiled with
//!   the `prometheus-exporter` feature.
//!
//! For ergonomics, the typed labels and the recorder are re-exported at
//! the crate root: external code can write `observability_metrics::HttpStatus`
//! instead of `observability_metrics::labels::HttpStatus`.

#![forbid(unsafe_code)]

pub mod labels;
pub mod metric_names;
pub mod recorder;

#[cfg(feature = "prometheus-exporter")]
pub mod prom_exporter;

pub use labels::{Attempt, BreakerSource, BreakerState, HttpStatus};
pub use recorder::{record_breaker_replaced, RunnerRecorder};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ═════════════════════════════════════════════════════════════════
// Generic metric point + registry
// ═════════════════════════════════════════════════════════════════
//
// Independent of the `metrics` global recorder. Useful when a caller
// wants an in-process snapshot it can inspect (tests, debug surfaces,
// services that do their own aggregation).

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricPoint {
    pub name: String,
    pub metric_type: MetricType,
    pub value: f64,
    pub timestamp_ms: u64,
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricType { Counter, Gauge, Histogram, Summary }

#[derive(Debug, Clone, Default)]
pub struct MetricRegistry {
    pub metrics: Vec<MetricPoint>,
}

impl MetricRegistry {
    pub fn new() -> Self { Self::default() }
    pub fn record(&mut self, point: MetricPoint) { self.metrics.push(point); }
    pub fn len(&self) -> usize { self.metrics.len() }
    pub fn is_empty(&self) -> bool { self.metrics.is_empty() }
    pub fn get(&self, name: &str) -> Vec<&MetricPoint> {
        self.metrics.iter().filter(|m| m.name == name).collect()
    }
    pub fn latest(&self, name: &str) -> Option<&MetricPoint> {
        self.metrics.iter().rev().find(|m| m.name == name)
    }
    pub fn clear(&mut self) { self.metrics.clear(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(name: &str, val: f64) -> MetricPoint {
        MetricPoint {
            name: name.into(), metric_type: MetricType::Gauge,
            value: val, timestamp_ms: 0, labels: BTreeMap::new(),
        }
    }

    #[test]
    fn registry_basic() {
        let mut r = MetricRegistry::new();
        r.record(pt("cpu", 0.75));
        assert_eq!(r.len(), 1);
        assert_eq!(r.latest("cpu").unwrap().value, 0.75);
    }

    #[test]
    fn registry_filter() {
        let mut r = MetricRegistry::new();
        r.record(pt("cpu", 0.5));
        r.record(pt("mem", 0.8));
        r.record(pt("cpu", 0.9));
        assert_eq!(r.get("cpu").len(), 2);
    }

    #[test]
    fn metric_point_serializes() {
        let p = pt("x", 1.5);
        let j = serde_json::to_string(&p).unwrap();
        let b: MetricPoint = serde_json::from_str(&j).unwrap();
        assert_eq!(b.value, 1.5);
    }
}
