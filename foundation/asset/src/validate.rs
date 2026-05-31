//! Operator-config vs manifest consistency checker.
//!
//! Pure library — no I/O. Caller loads two sets of `Asset` declarations
//! (the binary's manifest + the operator's deployment config) into
//! memory, hands both to [`validate_operator_assets`], and gets back a
//! [`ValidationReport`] that distinguishes hard errors (deployment
//! cannot proceed) from informational warnings (operator should know
//! but it's not necessarily wrong).
//!
//! This is the library half of `aoctl audit config`. The dsc driver
//! `dsc-intn-ao-config` is a thin wrapper that loads the two
//! graphs from disk and calls this function.
//!
//! # What gets checked
//!
//! Errors (deployment INVALID — operator must act):
//! 1. Operator config requests a capability that the matching
//!    manifest asset doesn't grant (a CONTRADICTION between intent
//!    and implementation).
//! 2. Operator config has two assets with the same `(kind, id)` but
//!    different capability sets (ambiguity).
//!
//! Warnings (deployment valid; operator should know):
//! 3. **Wish-list entries** — operator config declares an asset that
//!    no binary's manifest implements yet. Allowed by design; the
//!    warning carries the explicit `unimplemented: true` flag so
//!    consumers (CI gates, GUI badges, roadmap aggregators) can
//!    distinguish wish-list from implemented assets cleanly.
//! 4. Manifest implements an asset the operator config doesn't
//!    mention (binary supports more than the operator opted into).
//! 5. Operator config grants strictly fewer capabilities than the
//!    manifest implements (informational — the operator narrowed
//!    the surface, which is usually intentional).
//!
//! # What does NOT get checked here
//!
//! - YAML parsing — caller's responsibility
//! - Capability semantics — this just compares set membership
//! - Cross-asset relationships — a separate `validate_relationships`
//!   pass would handle that
//!
//! # Example
//!
//! ```
//! use foundation_asset::{
//!     validate_operator_assets, Asset, AssetKind, AssetMeta, ApplicationKind,
//!     AssetProvenance, BackupSystemMeta, Capability, IdentityKey,
//! };
//! use foundation_asset::provenance::{DiscoverySource, Fabric, ProvenanceRecord};
//!
//! // Manifest: aoctl-mig was built with veeam + cohesity emit support.
//! let manifest = vec![
//!     mock_asset("veeam_data_platform", "Veeam Data Platform", "Veeam Software AB",
//!                [Capability::emittable()],
//!                AssetProvenance::Manifest { binary: "aoctl-mig".into() }),
//!     mock_asset("cohesity_dataprotect", "Cohesity DataProtect", "Cohesity Inc.",
//!                [Capability::emittable()],
//!                AssetProvenance::Manifest { binary: "aoctl-mig".into() }),
//! ];
//!
//! // Operator config: only veeam enabled, but with broader capabilities than manifest.
//! let operator = vec![
//!     mock_asset("veeam_data_platform", "Veeam Data Platform", "Veeam Software AB",
//!                [Capability::emittable(), Capability::extractable()],
//!                AssetProvenance::Config { source: "/etc/ao/registries/backup_products.yml".into() }),
//! ];
//!
//! let report = validate_operator_assets(&manifest, &operator);
//! assert!(!report.is_valid());  // veeam asks for `extractable` but manifest only has `emittable`
//! assert_eq!(report.errors.len(), 1);
//! // cohesity is implemented but not configured — informational warning
//! assert_eq!(report.warnings.len(), 1);
//!
//! # fn mock_asset(
//! #     id: &str,
//! #     system_name: &str,
//! #     vendor: &str,
//! #     caps: impl IntoIterator<Item = Capability>,
//! #     prov: AssetProvenance,
//! # ) -> Asset {
//! #     Asset::new(
//! #         IdentityKey::Opaque { namespace: "backup_system".into(), value: id.into() },
//! #         AssetKind::Application(ApplicationKind::BackupSystem),
//! #         id,
//! #         AssetMeta::BackupSystem(BackupSystemMeta {
//! #             system_name: system_name.into(),
//! #             vendor: vendor.into(),
//! #             product_type: "protection_suite".into(),
//! #             version: None,
//! #         }),
//! #         ProvenanceRecord::new(DiscoverySource::Manual, Fabric::Unknown, 1.0, "validate-doctest"),
//! #     )
//! #     .with_capabilities(caps)
//! #     .with_asset_provenance(prov)
//! # }
//! ```

use crate::asset::Asset;
use crate::capability::Capability;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Outcome of cross-checking operator config against a manifest.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ValidationReport {
    pub errors: Vec<ValidationError>,
    pub warnings: Vec<ValidationWarning>,
}

impl ValidationReport {
    /// True iff `errors` is empty. Warnings do not invalidate.
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    /// Compact one-line summary suitable for CLI exit lines.
    pub fn summary(&self) -> String {
        format!(
            "{} error{}, {} warning{}.  config is {}.",
            self.errors.len(),
            if self.errors.len() == 1 { "" } else { "s" },
            self.warnings.len(),
            if self.warnings.len() == 1 { "" } else { "s" },
            if self.is_valid() { "VALID" } else { "INVALID" },
        )
    }
}

/// Hard validation errors. Each one means the operator's deployment
/// cannot proceed without operator action.
///
/// Note that operator configs are allowed to be **wish lists** —
/// declaring an asset that no binary implements is *not* an error.
/// It surfaces as a `ValidationWarning::Unimplemented` instead. Hard
/// errors are reserved for situations where the operator's intent
/// directly contradicts what an implementation provides (capability
/// mismatch, duplicate entry).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ValidationError {
    /// Operator config requests a capability the manifest's matching
    /// asset doesn't grant. The asset *is* implemented but the
    /// requested verb is not. Operator must either remove the
    /// capability or rebuild the binary with the relevant handler
    /// crate linked.
    CapabilityNotImplemented {
        kind_label: String,
        id: String,
        /// The capability the operator asked for.
        requested: String,
        /// What the manifest actually grants (sorted, for stable diff).
        granted: Vec<String>,
    },
    /// Two assets in the operator config share the same `(kind, id)`
    /// pair but have different capability sets. Ambiguity — the
    /// operator must consolidate them.
    DuplicateConfigEntry {
        kind_label: String,
        id: String,
    },
}

/// Informational findings. Don't block deployment but the operator
/// should usually know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ValidationWarning {
    /// Operator config declares an asset that no binary's manifest
    /// implements — i.e. a **wish-list entry**. Allowed: operators
    /// often declare aspirational targets ("we want acronis support
    /// eventually") so those assets surface in the GUI / docs even
    /// before any binary ships the handler. Carries the explicit
    /// `unimplemented` flag in the serialised report so consumers
    /// (CI gates, GUI badges) can filter cleanly.
    Unimplemented {
        kind_label: String,
        id: String,
        /// The capabilities the operator wished for. Useful for
        /// roadmap tools that tally "which vendors are most asked-for
        /// across deployments?".
        requested_caps: Vec<String>,
        /// Always `true` — explicit flag for downstream consumers
        /// that match by JSON shape rather than by the variant name.
        unimplemented: bool,
    },
    /// Manifest implements `(kind, id)` that the operator config
    /// doesn't mention. Common — operator chose not to expose it.
    /// Surface so operators are aware of unused implementation surface.
    ImplementedButNotConfigured {
        kind_label: String,
        id: String,
        granted: Vec<String>,
    },
    /// Operator config grants a STRICT subset of the manifest's
    /// capabilities. Almost always intentional, but surfaced so the
    /// operator can confirm.
    NarrowerCapabilities {
        kind_label: String,
        id: String,
        manifest_caps: Vec<String>,
        config_caps: Vec<String>,
    },
}

/// Cross-check operator-config asset declarations against a manifest.
///
/// `manifest`: assets carrying `AssetProvenance::Manifest { .. }` —
/// shipped with the binary, declares what it can handle.
/// `operator`: assets carrying `AssetProvenance::Config { .. }` —
/// declares what the operator's deployment permits.
///
/// Returns a `ValidationReport`. Caller decides what to do with it
/// (fail the binary's startup, print a CLI report, surface in GUI).
pub fn validate_operator_assets(
    manifest: &[Asset],
    operator: &[Asset],
) -> ValidationReport {
    let mut report = ValidationReport::default();

    // Index manifest assets by (kind_label, id) for O(1) lookup.
    let manifest_by_key: BTreeMap<(String, String), &Asset> = manifest
        .iter()
        .map(|a| ((a.kind.label(), a.name.clone()), a))
        .collect();

    // Track operator-side keys to detect duplicates.
    let mut operator_seen: BTreeSet<(String, String)> = BTreeSet::new();

    for op in operator {
        let key = (op.kind.label(), op.name.clone());

        if !operator_seen.insert(key.clone()) {
            report.errors.push(ValidationError::DuplicateConfigEntry {
                kind_label: key.0.clone(),
                id: key.1.clone(),
            });
            continue;
        }

        let Some(manifest_asset) = manifest_by_key.get(&key) else {
            // Wish-list entry: operator declared an asset no binary
            // implements yet. Allowed by design — surface as a
            // warning carrying the explicit `unimplemented: true`
            // flag.
            report.warnings.push(ValidationWarning::Unimplemented {
                kind_label: key.0,
                id: key.1,
                requested_caps: capability_labels_sorted(&op.capabilities),
                unimplemented: true,
            });
            continue;
        };

        // Capability subset check: every operator-requested capability
        // must be granted by the manifest.
        for requested in &op.capabilities {
            if !manifest_asset.capabilities.contains(requested) {
                report.errors.push(ValidationError::CapabilityNotImplemented {
                    kind_label: key.0.clone(),
                    id: key.1.clone(),
                    requested: requested.label(),
                    granted: capability_labels_sorted(&manifest_asset.capabilities),
                });
            }
        }

        // Narrower-capabilities warning (only emitted on subset, not on
        // mismatch — mismatch already emitted CapabilityNotImplemented).
        if op.capabilities.is_subset(&manifest_asset.capabilities)
            && op.capabilities.len() < manifest_asset.capabilities.len()
        {
            report.warnings.push(ValidationWarning::NarrowerCapabilities {
                kind_label: key.0.clone(),
                id: key.1.clone(),
                manifest_caps: capability_labels_sorted(&manifest_asset.capabilities),
                config_caps: capability_labels_sorted(&op.capabilities),
            });
        }
    }

    // Implemented-but-not-configured warnings: walk manifest, anything
    // not seen on the operator side gets a warning.
    for ((kind_label, id), manifest_asset) in &manifest_by_key {
        if !operator_seen.contains(&(kind_label.clone(), id.clone())) {
            report.warnings.push(ValidationWarning::ImplementedButNotConfigured {
                kind_label: kind_label.clone(),
                id: id.clone(),
                granted: capability_labels_sorted(&manifest_asset.capabilities),
            });
        }
    }

    report
}

fn capability_labels_sorted(caps: &BTreeSet<Capability>) -> Vec<String> {
    let mut v: Vec<String> = caps.iter().map(|c| c.label()).collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset::Asset;
    use crate::kind::{ApplicationKind, AssetKind, AssetMeta, BackupSystemMeta};
    use crate::identity::IdentityKey;
    use crate::provenance::{AssetProvenance, DiscoverySource, Fabric, ProvenanceRecord};

    fn mock(
        id: &str,
        system_name: &str,
        caps: impl IntoIterator<Item = Capability>,
        channel: AssetProvenance,
    ) -> Asset {
        Asset::new(
            IdentityKey::Opaque { namespace: "backup_system".into(), value: id.into() },
            AssetKind::Application(ApplicationKind::BackupSystem),
            id,
            AssetMeta::BackupSystem(BackupSystemMeta {
                system_name: system_name.into(),
                vendor: "test-vendor".into(),
                product_type: "protection_suite".into(),
                version: None,
            }),
            ProvenanceRecord::new(DiscoverySource::Manual, Fabric::Unknown, 1.0, "test"),
        )
        .with_capabilities(caps)
        .with_asset_provenance(channel)
    }

    fn manifest_chan() -> AssetProvenance {
        AssetProvenance::Manifest { binary: "aoctl-mig".into() }
    }

    fn config_chan() -> AssetProvenance {
        AssetProvenance::Config { source: "vendors.yml".into() }
    }

    #[test]
    fn matching_config_against_manifest_yields_no_errors() {
        let manifest = vec![mock("veeam", "Veeam Data Platform",
                                 [Capability::emittable()], manifest_chan())];
        let operator = vec![mock("veeam", "Veeam Data Platform",
                                 [Capability::emittable()], config_chan())];
        let r = validate_operator_assets(&manifest, &operator);
        assert!(r.is_valid());
        assert_eq!(r.errors.len(), 0);
        assert_eq!(r.warnings.len(), 0);
    }

    #[test]
    fn unimplemented_wish_list_asset_is_warning_not_error() {
        // Operator config declares Acronis even though no binary
        // ships emt-pct-acronis. This is a wish-list entry —
        // allowed, surfaces as a warning with unimplemented=true.
        let manifest = vec![mock("veeam", "Veeam Data Platform",
                                 [Capability::emittable()], manifest_chan())];
        let operator = vec![mock("acronis", "Acronis Cyber Protect",
                                 [Capability::emittable()], config_chan())];
        let r = validate_operator_assets(&manifest, &operator);
        assert!(r.is_valid(), "wish-list entries should not invalidate the report");
        assert_eq!(r.errors.len(), 0);
        // 1 warning for acronis (unimplemented) + 1 warning for veeam (implemented but not configured)
        assert_eq!(r.warnings.len(), 2);
        let unimpl = r.warnings.iter().find(|w| matches!(w,
            ValidationWarning::Unimplemented { id, unimplemented: true, .. } if id == "acronis"));
        assert!(unimpl.is_some(), "expected an Unimplemented warning for acronis with unimplemented=true");
    }

    #[test]
    fn capability_not_implemented_is_error() {
        let manifest = vec![mock("veeam", "Veeam Data Platform",
                                 [Capability::emittable()], manifest_chan())];
        let operator = vec![mock("veeam", "Veeam Data Platform",
                                 [Capability::emittable(), Capability::extractable()], config_chan())];
        let r = validate_operator_assets(&manifest, &operator);
        assert!(!r.is_valid());
        assert!(matches!(
            &r.errors[0],
            ValidationError::CapabilityNotImplemented { requested, .. } if requested == "extractable"
        ));
    }

    #[test]
    fn implemented_but_not_configured_is_warning() {
        let manifest = vec![
            mock("veeam", "Veeam Data Platform", [Capability::emittable()], manifest_chan()),
            mock("cohesity", "Cohesity DataProtect", [Capability::emittable()], manifest_chan()),
        ];
        let operator = vec![mock("veeam", "Veeam Data Platform",
                                 [Capability::emittable()], config_chan())];
        let r = validate_operator_assets(&manifest, &operator);
        assert!(r.is_valid());
        assert_eq!(r.warnings.len(), 1);
        assert!(matches!(
            &r.warnings[0],
            ValidationWarning::ImplementedButNotConfigured { id, .. } if id == "cohesity"
        ));
    }

    #[test]
    fn narrower_capabilities_is_warning() {
        let manifest = vec![mock("veeam", "Veeam Data Platform",
                                 [Capability::emittable(), Capability::extractable()], manifest_chan())];
        let operator = vec![mock("veeam", "Veeam Data Platform",
                                 [Capability::emittable()], config_chan())];
        let r = validate_operator_assets(&manifest, &operator);
        assert!(r.is_valid());
        assert_eq!(r.warnings.len(), 1);
        assert!(matches!(
            &r.warnings[0],
            ValidationWarning::NarrowerCapabilities { config_caps, .. } if config_caps == &vec!["emittable".to_string()]
        ));
    }

    #[test]
    fn duplicate_config_entry_is_error() {
        let manifest = vec![mock("veeam", "Veeam Data Platform",
                                 [Capability::emittable()], manifest_chan())];
        let operator = vec![
            mock("veeam", "Veeam Data Platform", [Capability::emittable()], config_chan()),
            mock("veeam", "Veeam Data Platform", [Capability::extractable()], config_chan()),
        ];
        let r = validate_operator_assets(&manifest, &operator);
        assert!(!r.is_valid());
        assert!(r.errors.iter().any(|e|
            matches!(e, ValidationError::DuplicateConfigEntry { id, .. } if id == "veeam")
        ));
    }

    #[test]
    fn report_summary_renders() {
        let mut r = ValidationReport::default();
        assert_eq!(r.summary(), "0 errors, 0 warnings.  config is VALID.");
        r.errors.push(ValidationError::DuplicateConfigEntry {
            kind_label: "x".into(),
            id: "y".into(),
        });
        assert_eq!(r.summary(), "1 error, 0 warnings.  config is INVALID.");
    }
}
