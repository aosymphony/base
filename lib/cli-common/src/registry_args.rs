//! `--registry-config` CLI integration.
//!
//! Mirrors the `--persistence-config` pattern: a clap-flattened arg
//! struct that any CLI can embed, plus a `load()` helper that reads
//! the registry YAML (or returns an empty registry if no path was
//! given), plus an `enforce()` helper for capability gates.
//!
//! Each `Registry` is named (`vendors`, `db_engines`,
//! `transfer_protocols`, ...) and the loader expects ONE registry
//! per file. CLIs that need multiple registries (e.g. `aoex-migr`
//! gates VendorId AND SchedulingEngine) accept multiple
//! `--registry-config` paths and look up by name.

use clap::Args;
use base_registry::{KnownCapability, Registry, RegistryError};
use std::collections::HashMap;
use std::path::PathBuf;

/// Clap-flattenable args for `--registry-config`.
///
/// Multiple paths can be supplied; each file declares one named
/// registry (`vendors`, `db_engines`, ...). The CLI looks up by
/// name when it needs to gate a specific kind of entry.
///
/// Empty (no flag passed) means "no gating": every built-in is
/// allowed, every capability is allowed, and `Custom(..)` ids are
/// rejected (no way to validate them without a registry).
#[derive(Args, Debug, Clone, Default)]
pub struct RegistryArgs {
    /// Path to a YAML file declaring a `Registry` (vendors,
    /// db_engines, transfer_protocols, etc.). May be repeated to
    /// supply multiple named registries.
    #[arg(
        long = "registry-config",
        value_name = "REGISTRY_CONFIG",
        env = "AO_REGISTRY_CONFIG",
        // One path per flag occurrence; the flag can be repeated to
        // load multiple named registries. Without `num_args = 1` clap
        // would greedily consume the following subcommand as another
        // value.
        num_args = 1,
    )]
    pub paths: Vec<PathBuf>,
}

impl RegistryArgs {
    /// Load every named registry from disk. Result keys are the
    /// `name:` field inside each YAML file.
    pub fn load(&self) -> Result<RegistrySet, RegistryError> {
        let mut by_name = HashMap::new();
        for p in &self.paths {
            let r: Registry<String> = Registry::from_yaml_file(p)?;
            by_name.insert(r.name.clone(), r);
        }
        Ok(RegistrySet { by_name })
    }
}

/// In-memory bundle of named registries loaded from disk.
#[derive(Debug, Clone, Default)]
pub struct RegistrySet {
    by_name: HashMap<String, Registry<String>>,
}

impl RegistrySet {
    /// True if NO `--registry-config` was supplied. In that case
    /// every gate is a no-op — built-ins are unrestricted, customs
    /// are forbidden.
    pub fn is_empty(&self) -> bool { self.by_name.is_empty() }

    /// Lookup a named registry. Returns `None` if not loaded.
    pub fn get(&self, name: &str) -> Option<&Registry<String>> {
        self.by_name.get(name)
    }

    /// Enforce that `id` exists in registry `registry_name` AND has
    /// the given capability. Returns `Ok(())` on permit, `Err`
    /// otherwise. If no registry by that name was loaded, this is a
    /// no-op (returns `Ok(())`) — built-ins are unrestricted when
    /// the operator did not opt into gating.
    pub fn enforce(
        &self,
        registry_name: &str,
        id: &str,
        cap: KnownCapability,
    ) -> Result<(), GateError> {
        let Some(reg) = self.by_name.get(registry_name) else {
            return Ok(());
        };
        let Some(entry) = reg.get(&id.to_string()) else {
            return Err(GateError::Unknown {
                registry: registry_name.into(),
                id: id.into(),
                allowed: reg.ids().cloned().collect(),
            });
        };
        if !entry.has_known(cap) {
            return Err(GateError::MissingCapability {
                registry: registry_name.into(),
                id: id.into(),
                capability: cap,
                granted: entry.capabilities.iter().cloned().collect(),
            });
        }
        Ok(())
    }
}

/// CLI-facing error type for failed registry gates. Implements
/// `Display` with operator-friendly messaging.
#[derive(Debug, thiserror::Error)]
pub enum GateError {
    #[error(
        "registry {registry:?}: id {id:?} is not enabled in this deployment.\n\
         enabled ids: {allowed:?}\n\
         add an entry for {id:?} to the registry, or pick from the enabled list."
    )]
    Unknown {
        registry: String,
        id: String,
        allowed: Vec<String>,
    },

    #[error(
        "registry {registry:?}: id {id:?} does not have capability {capability:?} \
         in this deployment.\n\
         granted capabilities: {granted:?}\n\
         add {capability:?} to the entry's `capabilities` list, or use a different command."
    )]
    MissingCapability {
        registry: String,
        id: String,
        capability: KnownCapability,
        granted: Vec<base_registry::Capability>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_tmp(yaml: &str) -> tempfile::NamedTempFile {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        write!(f, "{yaml}").unwrap();
        f
    }

    #[test]
    fn empty_args_means_no_gating() {
        let args = RegistryArgs::default();
        let set = args.load().unwrap();
        assert!(set.is_empty());
        // No registry → all gates are no-ops.
        assert!(set.enforce("vendors", "veeam", KnownCapability::Extractable).is_ok());
    }

    #[test]
    fn loaded_registry_gates_extract() {
        let f = write_tmp(
            r#"
name: vendors
entries:
  - id: veeam
    label: Veeam
    capabilities: [extractable, emittable]
  - id: avamar
    label: Dell EMC Avamar
    capabilities: [emittable]
"#,
        );
        let args = RegistryArgs { paths: vec![f.path().to_path_buf()] };
        let set = args.load().unwrap();
        assert!(!set.is_empty());

        // Veeam can be extracted → ok
        assert!(set.enforce("vendors", "veeam", KnownCapability::Extractable).is_ok());
        // Avamar cannot be extracted (only emittable) → fails
        let err = set.enforce("vendors", "avamar", KnownCapability::Extractable).unwrap_err();
        assert!(matches!(err, GateError::MissingCapability { .. }));
        // Unknown id → fails
        let err = set.enforce("vendors", "rubrik", KnownCapability::Extractable).unwrap_err();
        assert!(matches!(err, GateError::Unknown { .. }));
    }

    #[test]
    fn registry_not_loaded_is_no_op() {
        // Only loaded `vendors` — but caller asks about `db_engines`.
        let f = write_tmp("name: vendors\nentries: []\n");
        let args = RegistryArgs { paths: vec![f.path().to_path_buf()] };
        let set = args.load().unwrap();

        // No db_engines registry loaded → enforce is a no-op.
        assert!(set.enforce("db_engines", "oracle", KnownCapability::Extractable).is_ok());
    }
}
