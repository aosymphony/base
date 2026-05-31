//! # OpenTelemetry semantic-convention label keys
//!
//! OTLP defines a set of well-known attribute keys that describe
//! *where* telemetry came from: `service.name`, `k8s.pod.name`,
//! `host.name`, `db.system`, `deployment.environment`, etc. When
//! AO's manifests use `metadata.labels` that match these keys, the
//! manifest stack aligns with the telemetry stack — a dashboard
//! labeled `service.name=api` correlates naturally with OTLP spans
//! whose resource carries the same attribute.
//!
//! This module does three things:
//!
//! 1. **Canon**: declares the canonical set of OTLP-aligned label
//!    keys AO recognizes.
//! 2. **Warnings**: a linter that catches common typos (kebab-case
//!    instead of dotted, missing namespace, shadowing a canonical
//!    key with a differently-cased duplicate).
//! 3. **Normalization**: converts obvious mistakes into canonical
//!    form for round-trip interop with OTLP-aware tools.
//!
//! See the OpenTelemetry Semantic Conventions spec (v1.27+) for the
//! full key list; this module covers the subset relevant to AO
//! platform manifests (service / deployment / k8s / host / db).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

// ═══════════════════════════════════════════════════════════════════
// Canon — recognised label keys
// ═══════════════════════════════════════════════════════════════════

/// The subset of OTLP semantic-convention keys AO tooling treats as
/// canonical. Keys are the wire attribute names; the descriptor
/// documents what they mean and which OTLP group they belong to.
///
/// This list is deliberately a subset — AO recognises the widely-used
/// service / deployment / k8s / host / db keys and intentionally
/// omits long-tail signal-specific attributes (those belong on the
/// telemetry record itself, not on manifest metadata).
pub const CANONICAL_KEYS: &[(&str, OtlpGroup, &str)] = &[
    // ── Service ─────────────────────────────────────────────────
    ("service.name",            OtlpGroup::Service,    "Logical name of the service"),
    ("service.namespace",       OtlpGroup::Service,    "Logical grouping of services"),
    ("service.version",         OtlpGroup::Service,    "Version of the service"),
    ("service.instance.id",     OtlpGroup::Service,    "Unique instance identifier"),

    // ── Deployment ──────────────────────────────────────────────
    ("deployment.environment",  OtlpGroup::Deployment, "Environment (prod, staging, dev)"),

    // ── Kubernetes ──────────────────────────────────────────────
    ("k8s.cluster.name",        OtlpGroup::Kubernetes, "K8s cluster name"),
    ("k8s.namespace.name",      OtlpGroup::Kubernetes, "K8s namespace"),
    ("k8s.node.name",           OtlpGroup::Kubernetes, "K8s node"),
    ("k8s.pod.name",            OtlpGroup::Kubernetes, "K8s pod name"),
    ("k8s.container.name",      OtlpGroup::Kubernetes, "K8s container name"),
    ("k8s.deployment.name",     OtlpGroup::Kubernetes, "K8s deployment name"),
    ("k8s.statefulset.name",    OtlpGroup::Kubernetes, "K8s statefulset name"),
    ("k8s.daemonset.name",      OtlpGroup::Kubernetes, "K8s daemonset name"),
    ("k8s.job.name",            OtlpGroup::Kubernetes, "K8s job name"),
    ("k8s.cronjob.name",        OtlpGroup::Kubernetes, "K8s cronjob name"),

    // ── Host ────────────────────────────────────────────────────
    ("host.name",               OtlpGroup::Host,       "Hostname"),
    ("host.id",                 OtlpGroup::Host,       "Unique host identifier"),
    ("host.type",               OtlpGroup::Host,       "Host hardware type"),
    ("host.arch",               OtlpGroup::Host,       "Host architecture"),

    // ── Cloud ───────────────────────────────────────────────────
    ("cloud.provider",          OtlpGroup::Cloud,      "Cloud provider (aws, gcp, azure)"),
    ("cloud.region",            OtlpGroup::Cloud,      "Cloud region"),
    ("cloud.availability_zone", OtlpGroup::Cloud,      "Cloud availability zone"),
    ("cloud.account.id",        OtlpGroup::Cloud,      "Cloud account identifier"),

    // ── Database ────────────────────────────────────────────────
    ("db.system",               OtlpGroup::Database,   "Database system (postgresql, oracle, ...)"),
    ("db.name",                 OtlpGroup::Database,   "Database name"),
    ("db.user",                 OtlpGroup::Database,   "Database user"),

    // ── Process ─────────────────────────────────────────────────
    ("process.pid",             OtlpGroup::Process,    "Process ID"),
    ("process.executable.name", OtlpGroup::Process,    "Process executable name"),

    // ── AO-specific (namespaced ao.*) ───────────────────────────
    ("ao.product",              OtlpGroup::AoExtension, "AO product (ao-mft, ao-pct, ...)"),
    ("ao.tenant",               OtlpGroup::AoExtension, "AO tenant identifier"),
    ("ao.partner.id",           OtlpGroup::AoExtension, "AO partner identifier"),
];

/// Grouping of OTLP semantic-convention keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OtlpGroup {
    Service,
    Deployment,
    Kubernetes,
    Host,
    Cloud,
    Database,
    Process,
    /// AO-specific extension (namespaced under `ao.*`, not an
    /// upstream OpenTelemetry convention).
    AoExtension,
}

impl OtlpGroup {
    pub fn all() -> &'static [OtlpGroup] {
        &[
            OtlpGroup::Service, OtlpGroup::Deployment, OtlpGroup::Kubernetes,
            OtlpGroup::Host, OtlpGroup::Cloud, OtlpGroup::Database,
            OtlpGroup::Process, OtlpGroup::AoExtension,
        ]
    }
}

/// Return the descriptor for a canonical key, if it's recognised.
pub fn canonical(key: &str) -> Option<OtlpGroup> {
    CANONICAL_KEYS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, g, _)| *g)
}

// ═══════════════════════════════════════════════════════════════════
// Warnings
// ═══════════════════════════════════════════════════════════════════

/// A lint finding on a label key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LabelWarning {
    /// Key uses `-` or `_` where OTLP convention uses `.`
    /// (e.g. `service-name` → `service.name`).
    KebabOrSnakeCase {
        key: String,
        suggested: String,
    },
    /// Key differs only in case from a canonical key.
    CaseMismatch {
        key: String,
        canonical: String,
    },
    /// Two different labels normalize to the same canonical key.
    DuplicateAfterNormalize {
        keys: Vec<String>,
        canonical: String,
    },
    /// Key has an `ao.` prefix but doesn't match any known
    /// AO-specific extension key. Likely a typo.
    UnknownAoExtension { key: String },
}

impl LabelWarning {
    /// Human-readable summary.
    pub fn message(&self) -> String {
        match self {
            LabelWarning::KebabOrSnakeCase { key, suggested } => format!(
                "label key {key:?} uses non-dotted form; \
                 OTLP conventions use dots: {suggested:?}"
            ),
            LabelWarning::CaseMismatch { key, canonical } => format!(
                "label key {key:?} differs only in case from \
                 canonical key {canonical:?}"
            ),
            LabelWarning::DuplicateAfterNormalize { keys, canonical } => format!(
                "multiple label keys {keys:?} normalize to the same \
                 canonical key {canonical:?} — only one will be \
                 honoured in OTLP-aware tooling"
            ),
            LabelWarning::UnknownAoExtension { key } => format!(
                "label key {key:?} has an `ao.` prefix but doesn't match \
                 a known AO-specific extension — possible typo"
            ),
        }
    }
}

/// Lint a `metadata.labels` map for OTLP convention violations.
///
/// The linter is advisory — it never rejects; it returns a list of
/// warnings that the CLI can surface at `validate` time.
pub fn lint_labels(labels: &BTreeMap<String, String>) -> Vec<LabelWarning> {
    let mut warnings = Vec::new();
    let canon_set: BTreeSet<String> =
        CANONICAL_KEYS.iter().map(|(k, _, _)| k.to_string()).collect();
    let mut normalized_to_keys: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for key in labels.keys() {
        // Skip empty keys silently — lower-layer validation catches those.
        if key.is_empty() { continue; }

        // Normalize candidate: kebab -> dot, underscore -> dot, lowercase.
        let normalized = key.replace('-', ".").replace('_', ".").to_ascii_lowercase();

        // Record for duplicate detection
        normalized_to_keys
            .entry(normalized.clone())
            .or_default()
            .push(key.clone());

        // Case-mismatch check
        if !canon_set.contains(key) {
            if let Some(canonical) = canon_set.iter().find(|c| c.eq_ignore_ascii_case(key)) {
                warnings.push(LabelWarning::CaseMismatch {
                    key: key.clone(),
                    canonical: canonical.clone(),
                });
                continue;
            }
        }

        // Kebab / snake check — only if the normalized form IS canonical
        if !canon_set.contains(key) && canon_set.contains(&normalized) {
            warnings.push(LabelWarning::KebabOrSnakeCase {
                key: key.clone(),
                suggested: normalized.clone(),
            });
            continue;
        }

        // AO-extension typo check — starts with `ao.` but not in canon
        if key.starts_with("ao.") && !canon_set.contains(key) {
            warnings.push(LabelWarning::UnknownAoExtension {
                key: key.clone(),
            });
        }
    }

    // Duplicate-after-normalize check
    for (canonical, keys) in normalized_to_keys {
        if keys.len() > 1 {
            warnings.push(LabelWarning::DuplicateAfterNormalize {
                keys,
                canonical,
            });
        }
    }

    warnings
}

// ═══════════════════════════════════════════════════════════════════
// Normalization
// ═══════════════════════════════════════════════════════════════════

/// Return the canonical form of a label key if we recognise the
/// non-canonical variant. Used to repair obvious mistakes at import
/// time (for example, a Grafana dashboard using `service-name`).
///
/// Returns `None` if the key is already canonical or if we have no
/// safe repair to suggest.
pub fn canonicalize(key: &str) -> Option<&'static str> {
    // Exact match? already canonical
    if CANONICAL_KEYS.iter().any(|(k, _, _)| *k == key) {
        return None;
    }
    // Case-insensitive match
    for (k, _, _) in CANONICAL_KEYS {
        if k.eq_ignore_ascii_case(key) {
            return Some(*k);
        }
    }
    // Kebab/snake match after normalization
    let normalized = key.replace('-', ".").replace('_', ".").to_ascii_lowercase();
    for (k, _, _) in CANONICAL_KEYS {
        if *k == normalized {
            return Some(*k);
        }
    }
    None
}

/// Produce a new labels map where every key with a known
/// canonicalization is replaced. Keys we don't recognise are
/// passed through unchanged.
pub fn canonicalize_labels(
    labels: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in labels {
        let target = canonicalize(k).unwrap_or(k.as_str());
        out.insert(target.to_string(), v.clone());
    }
    out
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn canonical_keys_are_unique_and_dotted() {
        let mut seen = BTreeSet::new();
        // OpenTelemetry spec historically uses `cloud.availability_zone`
        // — the one canonical key with an underscore. All others must
        // be dotted only.
        const UNDERSCORE_EXCEPTIONS: &[&str] = &["cloud.availability_zone"];
        for (k, _, _) in CANONICAL_KEYS {
            assert!(!k.contains('-'), "canonical key {k:?} must not contain '-'");
            if !UNDERSCORE_EXCEPTIONS.contains(k) {
                assert!(!k.contains('_'), "canonical key {k:?} must not contain '_'");
            }
            assert!(seen.insert(k), "duplicate canonical key: {k:?}");
        }
    }

    #[test]
    fn canonical_lookup_works() {
        assert_eq!(canonical("service.name"), Some(OtlpGroup::Service));
        assert_eq!(canonical("k8s.pod.name"), Some(OtlpGroup::Kubernetes));
        assert_eq!(canonical("ao.product"), Some(OtlpGroup::AoExtension));
        assert_eq!(canonical("not.a.thing"), None);
    }

    #[test]
    fn lint_empty_labels_returns_empty_warnings() {
        let w = lint_labels(&BTreeMap::new());
        assert!(w.is_empty());
    }

    #[test]
    fn lint_accepts_canonical_keys() {
        let w = lint_labels(&labels(&[
            ("service.name", "api"),
            ("deployment.environment", "prod"),
            ("ao.tenant", "default"),
        ]));
        assert!(w.is_empty(), "expected no warnings, got {w:?}");
    }

    #[test]
    fn lint_flags_kebab_case() {
        let w = lint_labels(&labels(&[("service-name", "api")]));
        assert_eq!(w.len(), 1);
        match &w[0] {
            LabelWarning::KebabOrSnakeCase { key, suggested } => {
                assert_eq!(key, "service-name");
                assert_eq!(suggested, "service.name");
            }
            other => panic!("expected KebabOrSnakeCase, got {other:?}"),
        }
    }

    #[test]
    fn lint_flags_snake_case() {
        let w = lint_labels(&labels(&[("k8s_pod_name", "api-xyz")]));
        assert!(matches!(&w[0], LabelWarning::KebabOrSnakeCase { .. }));
    }

    #[test]
    fn lint_flags_case_mismatch() {
        let w = lint_labels(&labels(&[("Service.Name", "api")]));
        assert_eq!(w.len(), 1);
        match &w[0] {
            LabelWarning::CaseMismatch { key, canonical } => {
                assert_eq!(key, "Service.Name");
                assert_eq!(canonical, "service.name");
            }
            other => panic!("expected CaseMismatch, got {other:?}"),
        }
    }

    #[test]
    fn lint_flags_duplicate_after_normalize() {
        let w = lint_labels(&labels(&[
            ("service.name", "a"),
            ("service-name", "b"),
        ]));
        // One KebabOrSnakeCase + one DuplicateAfterNormalize
        assert!(w.iter().any(|x| matches!(x, LabelWarning::KebabOrSnakeCase { .. })));
        assert!(w.iter().any(|x| matches!(x, LabelWarning::DuplicateAfterNormalize { .. })));
    }

    #[test]
    fn lint_flags_unknown_ao_extension() {
        let w = lint_labels(&labels(&[("ao.teanant", "default")]));
        assert_eq!(w.len(), 1);
        assert!(matches!(&w[0], LabelWarning::UnknownAoExtension { .. }));
    }

    #[test]
    fn lint_ignores_non_otlp_labels() {
        // Free-form labels with no OTLP shape → no warnings.
        let w = lint_labels(&labels(&[
            ("my-custom-label", "x"),
            ("team", "platform"),
        ]));
        assert!(w.is_empty(), "got {w:?}");
    }

    #[test]
    fn canonicalize_returns_none_for_already_canonical() {
        assert_eq!(canonicalize("service.name"), None);
    }

    #[test]
    fn canonicalize_returns_canonical_for_kebab() {
        assert_eq!(canonicalize("service-name"), Some("service.name"));
    }

    #[test]
    fn canonicalize_is_case_insensitive() {
        assert_eq!(canonicalize("Service.Name"), Some("service.name"));
    }

    #[test]
    fn canonicalize_labels_rewrites_map() {
        let input = labels(&[
            ("service-name", "api"),
            ("deployment-environment", "prod"),
            ("team", "platform"),
        ]);
        let out = canonicalize_labels(&input);
        assert_eq!(out.get("service.name").map(String::as_str), Some("api"));
        assert_eq!(out.get("deployment.environment").map(String::as_str), Some("prod"));
        // Unknown keys pass through unchanged.
        assert_eq!(out.get("team").map(String::as_str), Some("platform"));
    }

    #[test]
    fn warning_messages_mention_the_offending_key() {
        let w = LabelWarning::KebabOrSnakeCase {
            key: "service-name".into(),
            suggested: "service.name".into(),
        };
        let msg = w.message();
        assert!(msg.contains("service-name"));
        assert!(msg.contains("service.name"));
    }

    #[test]
    fn otlp_group_all_includes_ao_extension() {
        assert!(OtlpGroup::all().contains(&OtlpGroup::AoExtension));
    }
}
