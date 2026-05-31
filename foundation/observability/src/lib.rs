//! `observability` — event sink abstraction for the
//! AO Platform.
//!
//! Long-running operations across the data services
//! (recovery plans, replication cycles, fs migrations,
//! database migrations) need to emit progress and
//! lifecycle events that operators can subscribe to. This
//! crate provides the [`EventSink`] trait and a small set
//! of concrete sinks.
//!
//! ## Event categories
//!
//! Three [`EventKind`] variants:
//!
//! - **Lifecycle** — discrete state transitions: "step
//!   started", "phase entered", "cycle completed".
//!   Already partially captured in per-job history
//!   records, but emitted in real time so operators can
//!   watch progress without polling the job state file.
//! - **Progress** — continuous "I'm X of Y done"
//!   updates: "copied 4.2 GB of 12.1 GB", "applied 47 of
//!   219 manifests", "tier 3 of 8". Tied to a unit
//!   string (e.g. "bytes", "files", "manifests").
//! - **Health** — gauges and counters for ongoing
//!   conditions: "replication lag = 64 KB", "workers
//!   active = 3 of 4", "queue depth = 12". For
//!   replication pipelines this is the operator's primary
//!   signal of whether things are keeping up.
//!
//! ## Sinks
//!
//! - [`NoopSink`] — silent. The default for tests and for
//!   production runs that don't want event streaming.
//! - [`StdoutLineSink`] — formatted human-readable text
//!   lines for CLI use.
//! - [`JsonLinesSink`] — one JSON object per line, for
//!   log files and downstream processing by log shippers.
//! - [`MultiSink`] — fan-out adapter that emits to
//!   multiple sinks (e.g. stdout AND a json file).
//!
//! ## Thread safety
//!
//! `EventSink: Send + Sync` so the same sink can be
//! shared across worker threads in the parallel recovery
//! scheduler. All shipped sinks are thread-safe by
//! construction (stdout writes are line-buffered at the
//! OS level, file sinks wrap a `Mutex<File>`).

#![forbid(unsafe_code)]

use base_cli_common::now_rfc3339;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::sync::Mutex;

// ─── Event types ─────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    /// RFC3339 timestamp when the event was emitted.
    pub timestamp: String,
    /// Crate or component that emitted the event.
    /// Examples: "orc-recovery", "ao-ai-replicate".
    pub source: String,
    /// What kind of event this is.
    pub kind: EventKind,
    /// Optional job/plan identifier this event belongs to.
    pub job_id: Option<String>,
    /// Optional step identifier within a multi-step job.
    pub step_id: Option<String>,
    /// Free-form additional context fields. Keys are
    /// well-known per source crate.
    pub fields: BTreeMap<String, EventValue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum EventKind {
    /// A discrete state transition.
    Lifecycle {
        /// What happened: "started", "completed",
        /// "failed", "skipped", "cancelled", etc.
        transition: String,
    },
    /// Continuous progress: current of total, with a
    /// unit label.
    Progress {
        current: u64,
        total: Option<u64>,
        unit: String,
    },
    /// A gauge or counter snapshot.
    Health {
        metric: String,
        value: f64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EventValue {
    String(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl From<&str> for EventValue {
    fn from(s: &str) -> Self {
        EventValue::String(s.to_string())
    }
}

impl From<String> for EventValue {
    fn from(s: String) -> Self {
        EventValue::String(s)
    }
}

impl From<i64> for EventValue {
    fn from(i: i64) -> Self {
        EventValue::Int(i)
    }
}

impl From<u64> for EventValue {
    fn from(u: u64) -> Self {
        EventValue::Int(u as i64)
    }
}

impl From<usize> for EventValue {
    fn from(u: usize) -> Self {
        EventValue::Int(u as i64)
    }
}

impl From<f64> for EventValue {
    fn from(f: f64) -> Self {
        EventValue::Float(f)
    }
}

impl From<bool> for EventValue {
    fn from(b: bool) -> Self {
        EventValue::Bool(b)
    }
}

// ─── Event builder helpers ───────────────────────────────────────

impl Event {
    pub fn lifecycle(source: &str, transition: &str) -> Self {
        Event {
            timestamp: now_rfc3339(),
            source: source.to_string(),
            kind: EventKind::Lifecycle {
                transition: transition.to_string(),
            },
            job_id: None,
            step_id: None,
            fields: BTreeMap::new(),
        }
    }

    pub fn progress(source: &str, current: u64, total: Option<u64>, unit: &str) -> Self {
        Event {
            timestamp: now_rfc3339(),
            source: source.to_string(),
            kind: EventKind::Progress {
                current,
                total,
                unit: unit.to_string(),
            },
            job_id: None,
            step_id: None,
            fields: BTreeMap::new(),
        }
    }

    pub fn health(source: &str, metric: &str, value: f64) -> Self {
        Event {
            timestamp: now_rfc3339(),
            source: source.to_string(),
            kind: EventKind::Health {
                metric: metric.to_string(),
                value,
            },
            job_id: None,
            step_id: None,
            fields: BTreeMap::new(),
        }
    }

    pub fn with_job(mut self, job_id: impl Into<String>) -> Self {
        self.job_id = Some(job_id.into());
        self
    }

    pub fn with_step(mut self, step_id: impl Into<String>) -> Self {
        self.step_id = Some(step_id.into());
        self
    }

    pub fn with_field(mut self, key: &str, value: impl Into<EventValue>) -> Self {
        self.fields.insert(key.to_string(), value.into());
        self
    }
}

// ─── EventSink trait ─────────────────────────────────────────────

/// A sink for events emitted by data-services operations.
/// Implementations must be `Send + Sync` so a single sink
/// can be shared across worker threads in the parallel
/// recovery scheduler.
pub trait EventSink: Send + Sync {
    fn emit(&self, event: &Event);
}

// ─── NoopSink ────────────────────────────────────────────────────

/// Sink that drops all events. Default for tests and for
/// production paths that don't want event streaming.
pub struct NoopSink;

impl NoopSink {
    pub fn new() -> Self {
        Self
    }
}

impl Default for NoopSink {
    fn default() -> Self {
        Self::new()
    }
}

impl EventSink for NoopSink {
    fn emit(&self, _event: &Event) {}
}

// ─── StdoutLineSink ──────────────────────────────────────────────

/// Sink that writes formatted human-readable lines to
/// stdout. Each event becomes one line in the form:
///
/// ```text
/// [TIMESTAMP] source kind job=ID step=ID  details
/// ```
///
/// Suitable for CLI tools where the operator is watching
/// the terminal. Stdout writes are atomic at the line
/// level on POSIX systems, so concurrent emissions from
/// multiple threads will interleave but not corrupt.
pub struct StdoutLineSink;

impl StdoutLineSink {
    pub fn new() -> Self {
        Self
    }
}

impl Default for StdoutLineSink {
    fn default() -> Self {
        Self::new()
    }
}

impl EventSink for StdoutLineSink {
    fn emit(&self, event: &Event) {
        let line = format_event_line(event);
        // We use println! rather than writing to stdout
        // directly because println! takes the global
        // stdout lock per invocation, which serializes
        // writes from multiple threads.
        println!("{}", line);
    }
}

fn format_event_line(event: &Event) -> String {
    let mut s = String::new();
    s.push_str(&format!("[{}] {}", event.timestamp, event.source));
    match &event.kind {
        EventKind::Lifecycle { transition } => {
            s.push_str(&format!(" lifecycle:{}", transition));
        }
        EventKind::Progress {
            current,
            total,
            unit,
        } => {
            if let Some(t) = total {
                let pct = if *t > 0 {
                    (*current as f64 / *t as f64) * 100.0
                } else {
                    0.0
                };
                s.push_str(&format!(
                    " progress: {}/{} {} ({:.1}%)",
                    current, t, unit, pct
                ));
            } else {
                s.push_str(&format!(" progress: {} {}", current, unit));
            }
        }
        EventKind::Health { metric, value } => {
            s.push_str(&format!(" health: {}={}", metric, value));
        }
    }
    if let Some(job) = &event.job_id {
        s.push_str(&format!(" job={}", job));
    }
    if let Some(step) = &event.step_id {
        s.push_str(&format!(" step={}", step));
    }
    if !event.fields.is_empty() {
        s.push_str("  [");
        let parts: Vec<String> = event
            .fields
            .iter()
            .map(|(k, v)| format!("{}={}", k, format_event_value(v)))
            .collect();
        s.push_str(&parts.join(" "));
        s.push(']');
    }
    s
}

fn format_event_value(v: &EventValue) -> String {
    match v {
        EventValue::String(s) => s.clone(),
        EventValue::Int(i) => i.to_string(),
        EventValue::Float(f) => format!("{}", f),
        EventValue::Bool(b) => b.to_string(),
    }
}

// ─── JsonLinesSink ───────────────────────────────────────────────

/// Sink that writes one JSON object per line to a file.
/// Standard "jsonl" format compatible with most log
/// aggregators (Loki, Elasticsearch, Vector, etc).
///
/// Wraps the file in a `Mutex` so concurrent emissions
/// from multiple worker threads are serialized at the
/// per-line boundary. The mutex is held only for the
/// duration of one `write_all` call, so it doesn't
/// serialize the actual work — only the writes.
pub struct JsonLinesSink {
    file: Mutex<std::fs::File>,
}

impl JsonLinesSink {
    pub fn create(path: impl AsRef<std::path::Path>) -> std::io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        Ok(Self {
            file: Mutex::new(file),
        })
    }
}

impl EventSink for JsonLinesSink {
    fn emit(&self, event: &Event) {
        let json = match serde_json::to_string(event) {
            Ok(s) => s,
            Err(_) => return, // serialization failure: drop the event
        };
        let mut line = json;
        line.push('\n');
        if let Ok(mut f) = self.file.lock() {
            // Best-effort write; if it fails, the event is
            // dropped. This matches the contract of all
            // sinks: emission is fire-and-forget.
            let _ = f.write_all(line.as_bytes());
        }
    }
}

// ─── MultiSink ───────────────────────────────────────────────────

/// Fan-out adapter that emits each event to multiple
/// sinks. Useful for "stream to stdout AND record to a
/// json file" patterns.
pub struct MultiSink {
    sinks: Vec<Box<dyn EventSink>>,
}

impl MultiSink {
    pub fn new(sinks: Vec<Box<dyn EventSink>>) -> Self {
        Self { sinks }
    }
}

impl EventSink for MultiSink {
    fn emit(&self, event: &Event) {
        for sink in &self.sinks {
            sink.emit(event);
        }
    }
}

// ─── CapturingSink (test utility) ────────────────────────────────

/// Test-only sink that captures every event into an
/// internal `Vec` for assertion. Thread-safe via `Mutex`.
/// Not part of the production sink set.
pub struct CapturingSink {
    events: Mutex<Vec<Event>>,
}

impl CapturingSink {
    pub fn new() -> Self {
        Self {
            events: Mutex::new(Vec::new()),
        }
    }

    pub fn snapshot(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }

    pub fn count(&self) -> usize {
        self.events.lock().unwrap().len()
    }

    pub fn clear(&self) {
        self.events.lock().unwrap().clear();
    }
}

impl Default for CapturingSink {
    fn default() -> Self {
        Self::new()
    }
}

impl EventSink for CapturingSink {
    fn emit(&self, event: &Event) {
        self.events.lock().unwrap().push(event.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn lifecycle_event_builder() {
        let e = Event::lifecycle("orc-recovery", "started")
            .with_job("plan-1")
            .with_step("restore-db")
            .with_field("description", "restore database");
        match e.kind {
            EventKind::Lifecycle { transition } => {
                assert_eq!(transition, "started");
            }
            _ => panic!("expected Lifecycle"),
        }
        assert_eq!(e.job_id.as_deref(), Some("plan-1"));
        assert_eq!(e.step_id.as_deref(), Some("restore-db"));
        assert_eq!(e.fields.len(), 1);
    }

    #[test]
    fn progress_event_with_total() {
        let e = Event::progress("ao-ai-replicate", 4_200_000_000, Some(12_100_000_000), "bytes");
        match e.kind {
            EventKind::Progress {
                current,
                total,
                unit,
            } => {
                assert_eq!(current, 4_200_000_000);
                assert_eq!(total, Some(12_100_000_000));
                assert_eq!(unit, "bytes");
            }
            _ => panic!("expected Progress"),
        }
    }

    #[test]
    fn progress_event_without_total() {
        let e = Event::progress("ao-ai-fs-migrate", 47, None, "files");
        match e.kind {
            EventKind::Progress {
                current,
                total,
                unit,
            } => {
                assert_eq!(current, 47);
                assert_eq!(total, None);
                assert_eq!(unit, "files");
            }
            _ => panic!("expected Progress"),
        }
    }

    #[test]
    fn health_event() {
        let e = Event::health("ao-ai-replicate", "lag_bytes", 65536.0);
        match e.kind {
            EventKind::Health { metric, value } => {
                assert_eq!(metric, "lag_bytes");
                assert_eq!(value, 65536.0);
            }
            _ => panic!("expected Health"),
        }
    }

    #[test]
    fn event_value_conversions() {
        // Round-trip through From impls
        let s = EventValue::from("hello");
        assert!(matches!(s, EventValue::String(_)));
        let i = EventValue::from(42i64);
        assert!(matches!(i, EventValue::Int(42)));
        let u = EventValue::from(42u64);
        assert!(matches!(u, EventValue::Int(42)));
        let f = EventValue::from(1.5);
        assert!(matches!(f, EventValue::Float(_)));
        let b = EventValue::from(true);
        assert!(matches!(b, EventValue::Bool(true)));
    }

    // ── NoopSink ───────────────────────────────────────────

    #[test]
    fn noop_sink_drops_events() {
        let sink = NoopSink::new();
        let e = Event::lifecycle("test", "ping");
        // Should not panic, no observable side effect
        sink.emit(&e);
        sink.emit(&e);
    }

    // ── CapturingSink ──────────────────────────────────────

    #[test]
    fn capturing_sink_records_events() {
        let sink = CapturingSink::new();
        sink.emit(&Event::lifecycle("test", "started"));
        sink.emit(&Event::progress("test", 5, Some(10), "files"));
        sink.emit(&Event::health("test", "queue_depth", 3.0));
        let snapshot = sink.snapshot();
        assert_eq!(snapshot.len(), 3);
        assert_eq!(sink.count(), 3);
        sink.clear();
        assert_eq!(sink.count(), 0);
    }

    #[test]
    fn capturing_sink_thread_safe() {
        use std::sync::Arc;
        let sink = Arc::new(CapturingSink::new());
        let mut handles = Vec::new();
        for i in 0..8 {
            let sink = sink.clone();
            handles.push(std::thread::spawn(move || {
                for j in 0..10 {
                    sink.emit(&Event::lifecycle("test", "tick").with_field("worker", i as i64).with_field("seq", j as i64));
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(sink.count(), 80);
    }

    // ── JsonLinesSink ──────────────────────────────────────

    #[test]
    fn jsonlines_sink_writes_one_line_per_event() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("events.jsonl");
        let sink = JsonLinesSink::create(&path).unwrap();
        sink.emit(&Event::lifecycle("test", "started").with_job("j1"));
        sink.emit(&Event::progress("test", 7, Some(10), "files").with_job("j1"));
        sink.emit(&Event::health("test", "lag", 100.0));

        let content = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 3);

        // Each line is a JSON object that round-trips
        for line in lines {
            let parsed: Event = serde_json::from_str(line).unwrap();
            assert_eq!(parsed.source, "test");
        }
    }

    #[test]
    fn jsonlines_sink_thread_safe() {
        use std::sync::Arc;
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("concurrent.jsonl");
        let sink = Arc::new(JsonLinesSink::create(&path).unwrap());
        let mut handles = Vec::new();
        for i in 0..4 {
            let sink = sink.clone();
            handles.push(std::thread::spawn(move || {
                for j in 0..25 {
                    sink.emit(
                        &Event::lifecycle("test", "tick")
                            .with_field("worker", i as i64)
                            .with_field("seq", j as i64),
                    );
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let content = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 100);
        // Each line must be valid JSON (no interleaved
        // partial writes)
        for line in lines {
            let _: Event = serde_json::from_str(line).unwrap();
        }
    }

    // ── MultiSink ──────────────────────────────────────────

    #[test]
    fn multi_sink_fans_out() {
        use std::sync::Arc;
        let cap1 = Arc::new(CapturingSink::new());
        let cap2 = Arc::new(CapturingSink::new());
        // Each captured sink wrapped in a Box-of-trait
        // requires a separate impl. We use a small
        // wrapper that delegates to the Arc'd inner.
        struct CapWrapper(Arc<CapturingSink>);
        impl EventSink for CapWrapper {
            fn emit(&self, e: &Event) {
                self.0.emit(e);
            }
        }
        let multi = MultiSink::new(vec![
            Box::new(CapWrapper(cap1.clone())),
            Box::new(CapWrapper(cap2.clone())),
        ]);
        multi.emit(&Event::lifecycle("test", "fanout"));
        multi.emit(&Event::lifecycle("test", "again"));
        assert_eq!(cap1.count(), 2);
        assert_eq!(cap2.count(), 2);
    }

    // ── Format helpers ─────────────────────────────────────

    #[test]
    fn format_lifecycle_line() {
        let e = Event::lifecycle("orc-recovery", "started").with_job("plan-1");
        let line = format_event_line(&e);
        assert!(line.contains("orc-recovery"));
        assert!(line.contains("lifecycle:started"));
        assert!(line.contains("job=plan-1"));
    }

    #[test]
    fn format_progress_line_with_total() {
        let e = Event::progress("ao-ai-fs-migrate", 47, Some(219), "files");
        let line = format_event_line(&e);
        assert!(line.contains("47/219 files"));
        assert!(line.contains("21.5%"));
    }

    #[test]
    fn format_progress_line_without_total() {
        let e = Event::progress("ao-ai-replicate", 1024, None, "bytes");
        let line = format_event_line(&e);
        assert!(line.contains("1024 bytes"));
        assert!(!line.contains("%"));
    }

    #[test]
    fn format_health_line() {
        let e = Event::health("ao-ai-replicate", "lag_bytes", 65536.0);
        let line = format_event_line(&e);
        assert!(line.contains("health: lag_bytes=65536"));
    }

    #[test]
    fn format_includes_extra_fields() {
        let e = Event::lifecycle("test", "tick")
            .with_field("worker", 3i64)
            .with_field("name", "alpha");
        let line = format_event_line(&e);
        assert!(line.contains("worker=3"));
        assert!(line.contains("name=alpha"));
    }
}
