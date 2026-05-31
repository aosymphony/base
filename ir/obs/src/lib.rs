//! # ir-obs — Observability migration IR
//!
//! Vendor-neutral dashboard + alert + SLO model that serves as the
//! pivot for cross-product observability-config translation.
//! Datadog dashboards, Splunk dashboards/saved-searches, Dynatrace
//! management zones + alerts, New Relic dashboards, Elastic
//! dashboards/visualizations, Grafana dashboards/alerts all
//! describe roughly the same kinds of things — panel layouts +
//! metric queries + alert rules + SLO definitions — in syntactically
//! incompatible notations. This IR captures the shared semantic
//! shape; the per-product `tfm/obs/<product>/` crates contain the
//! lift+lower transformers against it.
//!
//! obs is a *hybrid* category: dashboards / alerts are structural
//! (go through this IR + tfm transformers), but telemetry data
//! (historical metrics / logs / traces) is content that replays
//! verbatim through `emt/obs/<product>/` without IR translation.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

/// Root of the obs IR — a collection of dashboards (and, in future,
/// alerts + SLOs + notebooks). One IR document per source-product
/// extraction; consumers can union multiple if needed.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObsIr {
    pub dashboards: Vec<Dashboard>,
}

/// A single dashboard — equivalent to a Grafana dashboard, a
/// Datadog dashboard, a Kibana visualization-as-dashboard.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dashboard {
    /// Stable vendor-side identifier (Grafana `uid`, Datadog
    /// `id`, etc.). Empty string when the source body lacks one.
    pub uid: String,
    /// Human-readable title.
    pub title: String,
    /// Free-form tags (one shape per cat, but `Vec<String>` is the
    /// least-common denominator everyone has).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Optional folder / group path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Dashboard-scoped template variables.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Variable>,
    /// Panels in display order. The semantic order matches the
    /// vendor-native order — IR doesn't preserve grid positions
    /// (those are captured per-panel in `Panel.grid_pos`).
    #[serde(default)]
    pub panels: Vec<Panel>,
    /// Time range default for the dashboard (e.g. "now-6h to now").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_range: Option<String>,
}

/// A single panel within a dashboard.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    /// Vendor-stable panel id within the dashboard.
    pub id: u64,
    /// Panel display title.
    pub title: String,
    /// Canonical panel type — `graph`, `timeseries`, `stat`,
    /// `gauge`, `bar`, `pie`, `table`, `heatmap`, `logs`, `text`,
    /// `row`, ... (Grafana-shaped; per-product lift normalises
    /// vendor types to this vocabulary).
    pub panel_type: String,
    /// Query / target list. Each query targets a datasource (which
    /// the vendor lifts via its own connection-id).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queries: Vec<Query>,
    /// Grid position (display layout). `x` / `y` / `w` / `h`
    /// in vendor-native units; consumers normalise per their target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_pos: Option<GridPos>,
    /// Optional description / text body (for `text` panels especially).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Panel-scoped variables / overrides — vendor-specific bag.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extras: BTreeMap<String, IrValue>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Query {
    /// Datasource identifier (Grafana ref name, Datadog source slug,
    /// Splunk index, etc.).
    pub datasource: String,
    /// Query string (PromQL / LogQL / SPL / EQL / etc.). Per-product
    /// lift / lower may translate this expression when migrating
    /// across query languages (out of scope for the IR — captured
    /// verbatim).
    pub expr: String,
    /// Optional legend / label format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legend: Option<String>,
    /// Query-specific extras.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extras: BTreeMap<String, IrValue>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct GridPos {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    /// Variable kind — `query`, `constant`, `interval`, `custom`,
    /// `datasource`, etc.
    pub kind: String,
    /// Optional default value / current value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    /// Optional underlying query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

/// IR-internal value type — same shape as in `mig-lib-ir-cm`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IrValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Seq(Vec<IrValue>),
    Map(BTreeMap<String, IrValue>),
}

impl Default for IrValue {
    fn default() -> Self { IrValue::Null }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("not yet implemented")]
    NotImplemented,
    #[error("ir decode: {0}")]
    Decode(String),
    #[error("ir encode: {0}")]
    Encode(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_through_serde_json() {
        let ir = ObsIr {
            dashboards: vec![Dashboard {
                uid: "abc-123".into(),
                title: "prod overview".into(),
                tags: vec!["prod".into(), "overview".into()],
                folder: Some("Production".into()),
                variables: vec![Variable {
                    name: "env".into(),
                    kind: "query".into(),
                    current: Some("prod".into()),
                    query: Some("label_values(env)".into()),
                }],
                panels: vec![Panel {
                    id: 1,
                    title: "qps".into(),
                    panel_type: "timeseries".into(),
                    queries: vec![Query {
                        datasource: "prometheus".into(),
                        expr: "rate(http_requests_total[1m])".into(),
                        legend: Some("{{instance}}".into()),
                        extras: BTreeMap::new(),
                    }],
                    grid_pos: Some(GridPos { x: 0, y: 0, w: 12, h: 8 }),
                    description: None,
                    extras: BTreeMap::new(),
                }],
                time_range: Some("now-6h".into()),
            }],
        };
        let s = serde_json::to_string(&ir).unwrap();
        let parsed: ObsIr = serde_json::from_str(&s).unwrap();
        assert_eq!(ir, parsed);
    }

    #[test]
    fn empty_optional_fields_omitted_on_serialize() {
        let ir = ObsIr {
            dashboards: vec![Dashboard {
                uid: "x".into(),
                title: "minimal".into(),
                ..Default::default()
            }],
        };
        let json = serde_json::to_string(&ir).unwrap();
        // No `tags` / `folder` / `variables` / `time_range` keys when empty.
        assert!(!json.contains("\"tags\""), "json was: {json}");
        assert!(!json.contains("\"folder\""), "json was: {json}");
        assert!(!json.contains("\"variables\""), "json was: {json}");
        assert!(!json.contains("\"time_range\""), "json was: {json}");
    }
}
