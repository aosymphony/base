//! # manifest — declarative-manifest foundation
//!
//! Every AO manifest — dashboard, rule, view, protection policy,
//! recovery plan, migration job — follows one common shape that
//! mirrors the Kubernetes / Crossplane / Kyverno convention:
//!
//! ```yaml
//! apiVersion: ao.aomation.de/v1
//! kind: Dashboard
//! metadata:
//!   name: mft-partner-throughput
//!   namespace: default
//!   labels:
//!     product: ao-mft
//!     tenant: default
//!   annotations:
//!     description: "Per-partner transfer rate and error budget"
//! spec:
//!   # kind-specific body
//! ```
//!
//! This crate owns the envelope types (`ApiVersion`, `Kind`,
//! `Metadata`, `Manifest<T>`) and a `LabelSelector` that every
//! umbrella query uses (`aoctl manifests list --selector
//! product=ao-mft`).
//!
//! Kind-specific content (`Dashboard`, `Rule`, `View`, etc.) lives
//! in each product's own crate — e.g. `ao-obs-manifest-dashboard`.
//! This crate is product-agnostic.
//!
//! ## Taxonomy
//!
//! Four load-bearing words in the AO vocabulary:
//!
//! | Term | Meaning |
//! |---|---|
//! | **Asset** | A real-world thing discovered or managed (Server, DB, VM) |
//! | **Manifest** | A declarative spec authored by human or agent (this crate) |
//! | **Artifact** | A produced output of a platform operation (AO-AIP, backup, report) |
//! | **Resource** (OTel) | Origin of a telemetry signal (service.name=..., host.name=...) |

#![forbid(unsafe_code)]

pub mod otlp;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

// ═══════════════════════════════════════════════════════════════════
// ApiVersion
// ═══════════════════════════════════════════════════════════════════

/// The current AO manifest API group.
pub const AO_API_GROUP: &str = "ao.aomation.de";

/// The current AO manifest API version (group + version).
pub const AO_API_VERSION: &str = "ao.aomation.de/v1";

/// Split an `apiVersion` string into (group, version).
pub fn split_api_version(s: &str) -> (&str, &str) {
    match s.split_once('/') {
        Some((g, v)) => (g, v),
        None => ("", s), // "v1" with no group — legacy tolerance
    }
}

// ═══════════════════════════════════════════════════════════════════
// Kind registry
// ═══════════════════════════════════════════════════════════════════

/// Every concrete manifest kind in the AO vocabulary.
///
/// Kinds added here without a corresponding product-crate
/// implementation still parse (as raw JSON specs); the product crate
/// is what validates and applies them.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub enum Kind {
    // Observability
    Dashboard,
    Rule,
    View,
    // Protect
    Policy,
    // Recovery
    Plan,
    // Migrate
    Job,
    // Catchall for forward compatibility / third-party extensions
    Other(&'static str),
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Dashboard => "Dashboard",
            Kind::Rule => "Rule",
            Kind::View => "View",
            Kind::Policy => "Policy",
            Kind::Plan => "Plan",
            Kind::Job => "Job",
            Kind::Other(s) => s,
        }
    }

    /// The product that owns this kind. Returns None for cross-cutting
    /// or third-party kinds.
    pub fn product(self) -> Option<&'static str> {
        Some(match self {
            Kind::Dashboard | Kind::Rule | Kind::View => "ao-obs",
            Kind::Policy => "ao-pct",
            Kind::Plan => "ao-rec",
            Kind::Job => "ao-mig",
            Kind::Other(_) => return None,
        })
    }

    pub fn from_str(s: &str) -> Kind {
        match s {
            "Dashboard" => Kind::Dashboard,
            "Rule" => Kind::Rule,
            "View" => Kind::View,
            "Policy" => Kind::Policy,
            "Plan" => Kind::Plan,
            "Job" => Kind::Job,
            _ => {
                // Leak the string — acceptable because Kind values are
                // typically handful of constants registered at startup;
                // this is used for extension kinds which are also
                // bounded in practice.
                Kind::Other(Box::leak(s.to_string().into_boxed_str()))
            }
        }
    }
}

// ═══════════════════════════════════════════════════════════════════
// Metadata
// ═══════════════════════════════════════════════════════════════════

/// Standard manifest metadata. Every manifest carries the same
/// metadata block regardless of kind.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    /// Required. Unique within (namespace, kind).
    pub name: String,
    /// Optional. Defaults to "default" if absent.
    #[serde(default = "default_namespace")]
    pub namespace: String,
    /// Key-value labels used for selection and grouping.
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// Free-form annotations — not selectable, informational only.
    #[serde(default)]
    pub annotations: BTreeMap<String, String>,
}

fn default_namespace() -> String { "default".into() }

impl Metadata {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            namespace: "default".into(),
            labels: BTreeMap::new(),
            annotations: BTreeMap::new(),
        }
    }

    pub fn with_label(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.labels.insert(k.into(), v.into());
        self
    }
}

// ═══════════════════════════════════════════════════════════════════
// Manifest envelope
// ═══════════════════════════════════════════════════════════════════

/// A typed manifest. `Spec` is the kind-specific body; the envelope
/// carries the common apiVersion/kind/metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest<Spec> {
    pub api_version: String,
    /// Wire kind — stringly-typed because this crate doesn't know
    /// Spec's kind at deserialize time. Use [`Manifest::kind_enum`]
    /// to get the typed value.
    pub kind: String,
    pub metadata: Metadata,
    pub spec: Spec,
}

impl<Spec> Manifest<Spec> {
    pub fn new(kind: Kind, metadata: Metadata, spec: Spec) -> Self {
        Self {
            api_version: AO_API_VERSION.into(),
            kind: kind.as_str().into(),
            metadata,
            spec,
        }
    }

    pub fn kind_enum(&self) -> Kind {
        Kind::from_str(&self.kind)
    }
}

/// Type-erased manifest: keeps the spec as raw JSON so umbrella
/// commands (`aoctl manifests list`) can reason about the envelope
/// without knowing every concrete spec shape.
pub type AnyManifest = Manifest<serde_json::Value>;

// ═══════════════════════════════════════════════════════════════════
// Label selector
// ═══════════════════════════════════════════════════════════════════

/// Equality-based label selector. Matches if every `key=value` pair
/// is present in the manifest's labels. Kubernetes set-based
/// selectors (`in`, `notin`, `exists`) are a future extension.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LabelSelector {
    pub required: BTreeMap<String, String>,
}

impl LabelSelector {
    pub fn new() -> Self { Self::default() }

    /// Parse a Kubernetes-style selector string:
    /// `"product=ao-mft,tenant=default"`.
    pub fn parse(s: &str) -> Result<Self, ManifestError> {
        let mut sel = Self::new();
        for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            match part.split_once('=') {
                Some((k, v)) => {
                    sel.required.insert(k.trim().into(), v.trim().into());
                }
                None => {
                    return Err(ManifestError::InvalidSelector(format!(
                        "expected key=value, got {part:?}"
                    )));
                }
            }
        }
        Ok(sel)
    }

    pub fn with(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.required.insert(k.into(), v.into());
        self
    }

    /// Does `labels` satisfy this selector?
    pub fn matches(&self, labels: &BTreeMap<String, String>) -> bool {
        self.required
            .iter()
            .all(|(k, v)| labels.get(k).map(|got| got == v).unwrap_or(false))
    }
}

// ═══════════════════════════════════════════════════════════════════
// Validation
// ═══════════════════════════════════════════════════════════════════

#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("invalid apiVersion {0:?}; expected something like 'ao.aomation.de/v1'")]
    InvalidApiVersion(String),

    #[error("unknown or wrong kind: {0}")]
    UnknownKind(String),

    #[error("metadata.name is required and must be non-empty")]
    MissingName,

    #[error("invalid label selector: {0}")]
    InvalidSelector(String),

    #[error("yaml parse error: {0}")]
    Yaml(String),

    #[error("json parse error: {0}")]
    Json(String),

    #[error("validation failed: {0}")]
    Validation(String),
}

impl From<serde_yaml::Error> for ManifestError {
    fn from(e: serde_yaml::Error) -> Self { Self::Yaml(e.to_string()) }
}
impl From<serde_json::Error> for ManifestError {
    fn from(e: serde_json::Error) -> Self { Self::Json(e.to_string()) }
}

pub type ManifestResult<T> = Result<T, ManifestError>;

/// Validate the common envelope fields. Does not touch the spec —
/// each product's store performs its own kind-specific validation.
pub fn validate_envelope<Spec>(m: &Manifest<Spec>) -> ManifestResult<()> {
    let (group, version) = split_api_version(&m.api_version);
    if group != AO_API_GROUP || version.is_empty() {
        return Err(ManifestError::InvalidApiVersion(m.api_version.clone()));
    }
    if m.metadata.name.trim().is_empty() {
        return Err(ManifestError::MissingName);
    }
    Ok(())
}

// ═══════════════════════════════════════════════════════════════════
// Parsing
// ═══════════════════════════════════════════════════════════════════

/// Parse a single-document YAML manifest into a typed `Manifest<Spec>`.
pub fn parse_yaml<Spec>(yaml: &str) -> ManifestResult<Manifest<Spec>>
where
    Spec: for<'de> Deserialize<'de>,
{
    let m: Manifest<Spec> = serde_yaml::from_str(yaml)?;
    validate_envelope(&m)?;
    Ok(m)
}

/// Parse a multi-document YAML stream (separated by `---`) into a
/// list of type-erased manifests. Useful for `apply -f` where files
/// may contain mixed kinds.
pub fn parse_yaml_multi(yaml: &str) -> ManifestResult<Vec<AnyManifest>> {
    let mut out = Vec::new();
    for doc in serde_yaml::Deserializer::from_str(yaml) {
        let v: serde_yaml::Value = serde_yaml::Value::deserialize(doc)?;
        if v.is_null() {
            // blank section between --- separators
            continue;
        }
        // Serialize back through JSON to coerce into our AnyManifest type.
        // serde_yaml's value -> serde_json::value needs a round-trip.
        let json = serde_json::to_value(&v)?;
        let m: AnyManifest = serde_json::from_value(json)?;
        validate_envelope(&m)?;
        out.push(m);
    }
    Ok(out)
}

/// Downcast an `AnyManifest` to a typed `Manifest<Spec>` by
/// re-deserializing the spec. Fails if the spec shape doesn't match.
pub fn downcast_spec<Spec>(m: AnyManifest) -> ManifestResult<Manifest<Spec>>
where
    Spec: for<'de> Deserialize<'de>,
{
    let spec: Spec = serde_json::from_value(m.spec)?;
    Ok(Manifest {
        api_version: m.api_version,
        kind: m.kind,
        metadata: m.metadata,
        spec,
    })
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
    struct DummySpec {
        title: String,
        rows: u32,
    }

    fn sample_yaml() -> &'static str {
        r#"
apiVersion: ao.aomation.de/v1
kind: Dashboard
metadata:
  name: mft-partner-throughput
  namespace: default
  labels:
    product: ao-mft
    tenant: default
  annotations:
    description: "Per-partner transfer rate"
spec:
  title: "MFT partner throughput"
  rows: 4
"#
    }

    #[test]
    fn parse_single_manifest_roundtrip() {
        let m: Manifest<DummySpec> = parse_yaml(sample_yaml()).unwrap();
        assert_eq!(m.kind, "Dashboard");
        assert_eq!(m.kind_enum(), Kind::Dashboard);
        assert_eq!(m.metadata.name, "mft-partner-throughput");
        assert_eq!(m.metadata.namespace, "default");
        assert_eq!(m.spec.title, "MFT partner throughput");
        assert_eq!(m.spec.rows, 4);
    }

    #[test]
    fn parse_any_manifest_preserves_spec_as_json() {
        let docs = parse_yaml_multi(sample_yaml()).unwrap();
        assert_eq!(docs.len(), 1);
        let m = &docs[0];
        assert_eq!(m.kind, "Dashboard");
        assert_eq!(m.spec["title"], "MFT partner throughput");
        assert_eq!(m.spec["rows"], 4);
    }

    #[test]
    fn parse_multi_document_yaml() {
        let yaml = format!(
            "{}\n---\n{}",
            sample_yaml(),
            sample_yaml().replace("mft-partner-throughput", "mft-tenant-summary")
        );
        let docs = parse_yaml_multi(&yaml).unwrap();
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].metadata.name, "mft-partner-throughput");
        assert_eq!(docs[1].metadata.name, "mft-tenant-summary");
    }

    #[test]
    fn parse_rejects_missing_api_version() {
        let yaml = r#"
kind: Dashboard
metadata:
  name: x
spec: {}
"#;
        let err = parse_yaml::<DummySpec>(yaml).unwrap_err();
        // missing required field manifests as a YAML error, not the
        // InvalidApiVersion one — both are acceptable "bad input"
        // signals. Assert we did fail.
        assert!(matches!(err, ManifestError::Yaml(_)));
    }

    #[test]
    fn parse_rejects_wrong_api_group() {
        let yaml = r#"
apiVersion: example.com/v1
kind: Dashboard
metadata:
  name: x
spec: {}
"#;
        let err = parse_yaml::<serde_json::Value>(yaml).unwrap_err();
        assert!(matches!(err, ManifestError::InvalidApiVersion(_)));
    }

    #[test]
    fn parse_rejects_empty_name() {
        let yaml = r#"
apiVersion: ao.aomation.de/v1
kind: Dashboard
metadata:
  name: ""
spec: {}
"#;
        let err = parse_yaml::<serde_json::Value>(yaml).unwrap_err();
        assert!(matches!(err, ManifestError::MissingName));
    }

    #[test]
    fn downcast_any_to_typed() {
        let any = &parse_yaml_multi(sample_yaml()).unwrap()[0];
        let typed: Manifest<DummySpec> = downcast_spec(any.clone()).unwrap();
        assert_eq!(typed.spec.title, "MFT partner throughput");
    }

    #[test]
    fn downcast_fails_on_wrong_spec_shape() {
        #[derive(Debug, Deserialize)]
        struct WrongShape {
            #[allow(dead_code)]
            unrelated_field: u64,
        }
        let any = parse_yaml_multi(sample_yaml()).unwrap().into_iter().next().unwrap();
        let err = downcast_spec::<WrongShape>(any).unwrap_err();
        assert!(matches!(err, ManifestError::Json(_)));
    }

    #[test]
    fn selector_parse_simple() {
        let sel = LabelSelector::parse("product=ao-mft,tenant=default").unwrap();
        assert_eq!(sel.required.len(), 2);
        assert_eq!(sel.required["product"], "ao-mft");
    }

    #[test]
    fn selector_parse_rejects_missing_equals() {
        let err = LabelSelector::parse("product:ao-mft").unwrap_err();
        assert!(matches!(err, ManifestError::InvalidSelector(_)));
    }

    #[test]
    fn selector_matches_required_labels() {
        let sel = LabelSelector::new().with("product", "ao-mft");
        let mut labels = BTreeMap::new();
        labels.insert("product".into(), "ao-mft".into());
        labels.insert("env".into(), "prod".into());
        assert!(sel.matches(&labels));
    }

    #[test]
    fn selector_rejects_mismatched_label() {
        let sel = LabelSelector::new().with("product", "ao-mft");
        let mut labels = BTreeMap::new();
        labels.insert("product".into(), "ao-obs".into());
        assert!(!sel.matches(&labels));
    }

    #[test]
    fn selector_rejects_missing_key() {
        let sel = LabelSelector::new().with("product", "ao-mft");
        let labels = BTreeMap::new();
        assert!(!sel.matches(&labels));
    }

    #[test]
    fn empty_selector_matches_everything() {
        let sel = LabelSelector::new();
        let labels = BTreeMap::new();
        assert!(sel.matches(&labels));
    }

    #[test]
    fn kind_product_mapping() {
        assert_eq!(Kind::Dashboard.product(), Some("ao-obs"));
        assert_eq!(Kind::Policy.product(), Some("ao-pct"));
        assert_eq!(Kind::Plan.product(), Some("ao-rec"));
        assert_eq!(Kind::Job.product(), Some("ao-mig"));
        assert_eq!(Kind::Other("Foo").product(), None);
    }

    #[test]
    fn split_api_version_returns_group_and_version() {
        assert_eq!(split_api_version("ao.aomation.de/v1"), ("ao.aomation.de", "v1"));
        assert_eq!(split_api_version("v1"), ("", "v1"));
    }

    #[test]
    fn metadata_defaults_namespace_to_default() {
        let yaml = r#"
apiVersion: ao.aomation.de/v1
kind: Dashboard
metadata:
  name: no-namespace
spec: {}
"#;
        let m: AnyManifest = parse_yaml(yaml).unwrap();
        assert_eq!(m.metadata.namespace, "default");
    }

    #[test]
    fn blank_documents_in_multi_yaml_are_skipped() {
        let yaml = "---\n---\n".to_string() + sample_yaml() + "\n---\n";
        let docs = parse_yaml_multi(&yaml).unwrap();
        assert_eq!(docs.len(), 1);
    }
}
