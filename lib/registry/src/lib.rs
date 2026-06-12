//! Vendor / engine / variant registry.
//!
//! Many AO IR enums (`VendorId`, `DatabaseEngine`, `FilesystemType`,
//! `StorageArrayVendor`, `SchedulingEngine`) define the universe of
//! built-in entries. *Which* of those entries are actually enabled in
//! a given deployment — and *what they can do* (discoverable in disc,
//! extractable in extr, emittable in emit, ...) — varies per customer.
//!
//! `Registry<T>` is the runtime-loaded catalogue that answers those
//! questions. It is built around three primitives:
//!
//! * `Capability` — what an entry is allowed to do in this deployment.
//! * `EntryDef`   — one row of the registry: id, label, capabilities,
//!                  metadata, and whether it is built-in or custom.
//! * `Registry<T>`— the loaded YAML catalogue, indexed by `T` (a key
//!                  type the consumer chooses, typically `String`).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use thiserror::Error;

/// What an entry can do in this deployment.
///
/// New capabilities can be added without breaking existing configs:
/// unknown variants deserialise to `Capability::Other(..)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", untagged)]
pub enum Capability {
    /// Built-in well-known capability.
    Known(KnownCapability),
    /// Forward-compatible escape hatch for custom deployments.
    Other(String),
}

/// Closed set of well-known capabilities understood by AO products.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnownCapability {
    /// `disc` can discover assets of this entry's kind.
    Discoverable,
    /// `extr` can extract migration IR from a live system of this kind.
    Extractable,
    /// `emit` (any product's emit layer) can produce output for this
    /// entry as a target.
    Emittable,
    /// `prot` can take/restore protection backups for this entry.
    Protectable,
    /// `mftr` can move data into / out of this entry.
    Transferable,
    /// `migr` is willing to *plan* migrations involving this entry
    /// (often equal to `Extractable | Emittable` but tracked
    /// separately so an entry can appear in plans without being
    /// touched by the platform — e.g. for paper-trail / audit-only
    /// migrations).
    Migratable,
    /// `wfen` can drive workflows targeting this entry.
    Orchestratable,
}

impl Capability {
    pub fn discoverable() -> Self { Capability::Known(KnownCapability::Discoverable) }
    pub fn extractable() -> Self  { Capability::Known(KnownCapability::Extractable) }
    pub fn emittable() -> Self    { Capability::Known(KnownCapability::Emittable) }
    pub fn protectable() -> Self  { Capability::Known(KnownCapability::Protectable) }
    pub fn transferable() -> Self { Capability::Known(KnownCapability::Transferable) }
    pub fn migratable() -> Self   { Capability::Known(KnownCapability::Migratable) }
    pub fn orchestratable() -> Self { Capability::Known(KnownCapability::Orchestratable) }
}

/// A single registry row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryDef {
    /// Stable string identifier — must match the serde-snake-case form
    /// of the corresponding IR enum variant (e.g. `spectrum_protect`)
    /// for built-ins, or any operator-chosen identifier for customs.
    pub id: String,

    /// Human-readable label for CLI / docs.
    pub label: String,

    /// `true` if this id maps to a known IR enum variant; `false` if
    /// it is a deployment-defined extension that requires `Custom(..)`
    /// handling in the consumer.
    #[serde(default = "default_true")]
    pub builtin: bool,

    /// Capabilities enabled for this entry in this deployment.
    #[serde(default)]
    pub capabilities: BTreeSet<Capability>,

    /// Free-form metadata (vendor URLs, license tier, contact, ...).
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

fn default_true() -> bool { true }

impl EntryDef {
    pub fn has(&self, cap: &Capability) -> bool {
        self.capabilities.contains(cap)
    }

    pub fn has_known(&self, k: KnownCapability) -> bool {
        self.capabilities.contains(&Capability::Known(k))
    }
}

/// In-memory registry.
///
/// `T` is the key type (typically `String`); the consumer is
/// responsible for converting between `T` and `EntryDef::id` (in
/// practice this is just `id.clone()` on lookup).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Registry<T: Ord = String> {
    /// Logical name of the registry (e.g. `vendors`, `db_engines`).
    pub name: String,
    /// Ordered map of id → entry definition.
    #[serde(default)]
    pub entries: BTreeMap<T, EntryDef>,
}

impl<T: Ord + Clone + From<String>> Registry<T> {
    /// Build a registry from a YAML file.
    pub fn from_yaml_file(path: impl AsRef<Path>) -> Result<Self, RegistryError> {
        let raw = std::fs::read_to_string(path.as_ref())
            .map_err(|e| RegistryError::Io(path.as_ref().display().to_string(), e))?;
        Self::from_yaml_str(&raw)
    }

    /// Build a registry from a YAML string.
    pub fn from_yaml_str(yaml: &str) -> Result<Self, RegistryError> {
        let file: RegistryFile = serde_yaml::from_str(yaml)?;
        let mut entries = BTreeMap::new();
        for entry in file.entries {
            let key = T::from(entry.id.clone());
            entries.insert(key, entry);
        }
        Ok(Registry { name: file.name, entries })
    }
}

impl<T: Ord> Registry<T> {
    /// Iterate entries with a given capability.
    pub fn with_capability<'a>(
        &'a self,
        cap: KnownCapability,
    ) -> impl Iterator<Item = (&'a T, &'a EntryDef)> + 'a {
        self.entries
            .iter()
            .filter(move |(_, e)| e.has_known(cap))
    }

    /// All ids enabled in this registry.
    pub fn ids(&self) -> impl Iterator<Item = &T> {
        self.entries.keys()
    }

    /// Lookup by id.
    pub fn get(&self, id: &T) -> Option<&EntryDef> {
        self.entries.get(id)
    }

    /// True if id is known *and* has the given capability.
    pub fn allows(&self, id: &T, cap: KnownCapability) -> bool {
        self.entries.get(id).map(|e| e.has_known(cap)).unwrap_or(false)
    }
}

/// On-disk YAML schema. Written separately from `Registry` so the
/// disk shape stays an array (preserves order on round-trip) while
/// in-memory is a map (cheap lookup).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct RegistryFile {
    name: String,
    #[serde(default)]
    entries: Vec<EntryDef>,
}

#[derive(Debug, Error)]
pub enum RegistryError {
    #[error("read {0}: {1}")]
    Io(String, #[source] std::io::Error),
    #[error("parse: {0}")]
    Parse(#[from] serde_yaml::Error),
    #[error("registry has no entry for id {0:?}")]
    UnknownId(String),
    #[error("entry {0:?} does not have capability {1:?}")]
    MissingCapability(String, KnownCapability),
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
name: vendors
entries:
  - id: veeam
    label: Veeam Backup & Replication
    capabilities: [discoverable, extractable, emittable, migratable]
  - id: cohesity
    label: Cohesity DataProtect
    capabilities: [discoverable, extractable, emittable, migratable]
  - id: avamar
    label: Dell EMC Avamar
    capabilities: [emittable]              # this deployment can only emit, not extract
  - id: spectrum_protect
    label: IBM Storage Protect
    capabilities: [extractable, emittable, migratable]
  - id: acme_internal_v3
    label: Acme Internal Backup v3
    builtin: false
    capabilities: [extractable, emittable]
    metadata:
      contact: ops@acme.example
      license_tier: enterprise
"#;

    #[test]
    fn loads_and_indexes() {
        let r: Registry<String> = Registry::from_yaml_str(SAMPLE).unwrap();
        assert_eq!(r.name, "vendors");
        assert_eq!(r.entries.len(), 5);
        assert!(r.allows(&"veeam".into(), KnownCapability::Extractable));
        assert!(!r.allows(&"avamar".into(), KnownCapability::Extractable));
        assert!(r.allows(&"avamar".into(), KnownCapability::Emittable));
        assert!(!r.entries.get("acme_internal_v3").unwrap().builtin);
    }

    #[test]
    fn iterates_by_capability() {
        let r: Registry<String> = Registry::from_yaml_str(SAMPLE).unwrap();
        let extractable: Vec<&str> =
            r.with_capability(KnownCapability::Extractable).map(|(k, _)| k.as_str()).collect();
        assert_eq!(extractable, vec!["acme_internal_v3", "cohesity", "spectrum_protect", "veeam"]);
    }
}
