//! Capabilities — what an asset is *allowed to do* in this deployment.
//!
//! Capabilities are stored on each `Asset` (`Asset::capabilities`) and
//! consulted by per-product CLIs at dispatch time. They are independent
//! of the asset's [`AssetProvenance`] — `Capability` answers "what can
//! this asset do?", `AssetProvenance` answers "where did the declaration
//! come from?".
//!
//! # Built-ins vs custom
//!
//! [`KnownCapability`] enumerates the verbs every AO product
//! understands. `Capability::Other(String)` is the escape hatch for
//! deployment-specific capabilities — recorded alongside built-ins,
//! interpreted by whatever code path consumes them.
//!
//! # Cross-crate coupling
//!
//! This is the same vocabulary the (now-superseded) `base/registry`
//! crate used. Hosting it in `foundation/asset` is what makes the
//! registry concept fold cleanly into the asset graph: an entry in a
//! YAML registry file becomes an `Asset` with a `Capability` set and an
//! `AssetProvenance::Config` channel.

use serde::{Deserialize, Serialize};

/// What an asset can do in this deployment.
///
/// New capabilities can be added without breaking existing serialised
/// asset declarations: unknown variants deserialise to
/// `Capability::Other(..)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Capability {
    /// Built-in well-known capability.
    Known(KnownCapability),
    /// Forward-compatible escape hatch for deployment-defined verbs.
    Other(String),
}

/// Closed set of well-known capabilities understood by AO products.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnownCapability {
    /// `dsc` can discover assets of this kind.
    Discoverable,
    /// `etr` can extract migration IR from a live system of this kind.
    Extractable,
    /// `emit` (any product's emit layer) can produce output for this
    /// kind as a target.
    Emittable,
    /// `pct` can take/restore protection backups for this kind.
    Protectable,
    /// `mft` can move data into / out of this kind.
    Transferable,
    /// `mig` is willing to *plan* migrations involving this kind.
    Migratable,

    // ─── Work-automation capability triplet ──────────────────────
    //
    // "Work-automation" is the umbrella for any product that
    // automates work. It decomposes into three INDEPENDENT
    // capabilities — a given product can carry any combination.
    //
    //   * SCHEDULES WORK     — "when does work fire?"
    //                          time / calendar / event triggers
    //   * FLOWS WORK         — "in what order does work run?"
    //                          dependency graph, conditional next steps
    //   * MANAGES WORKLOAD   — "where does work run, with what resources?"
    //                          resource allocation, queues, fair-share
    //
    // Common compound concepts in operator vocabulary:
    //
    //   * "WORKFLOW"         = scheduling + flow
    //                          (Airflow, Control-M, Automic, IWA)
    //   * "WORK-AUTOMATION"  = scheduling + flow + workload
    //                          (WGE, Stonebranch, full Control-M)
    //   * "SCHEDULER"        = scheduling only
    //                          (cron, systemd timers, Quartz)
    //   * "WORKLOAD MANAGER" = workload + (often) scheduling
    //                          (Slurm, Kubernetes batch)
    //
    //                          | scheduling | flow | workload |
    //   Linux kernel scheduler |     ✓      |  -   |    -     |   (CPU-level only)
    //   cron / systemd timers  |     ✓      |  -   |    -     |
    //   Quartz                 |     ✓      |  -   |    -     |
    //   Apache Airflow         |     ✓      |  ✓   |    -     |   workflow
    //   Argo Workflows         |     -      |  ✓   |    -     |   flow only (event-triggered)
    //   Apache NiFi            |     -      |  ✓   |    -     |
    //   Slurm                  |     ✓      |  -   |    ✓     |   HPC workload manager
    //   Kubernetes CronJob     |     ✓      |  -   |    ✓     |
    //   Kubernetes Workflow    |     -      |  ✓   |    ✓     |
    //   BMC Control-M          |     ✓      |  ✓   |    ✓     |   work-automation (full)
    //   Automic / IWA / HCL WA |     ✓      |  ✓   |    ✓     |   work-automation
    //   Stonebranch UAC        |     ✓      |  ✓   |    ✓     |   work-automation
    //   AO WGE                 |     ✓      |  ✓   |    ✓     |   work-automation

    /// The asset SCHEDULES WORK — triggers the start of work based
    /// on time / calendar / event (cron, systemd timers, Quartz,
    /// Airflow `schedule_interval`, Control-M scheduler, Linux
    /// kernel scheduler at CPU level).
    Schedulable,
    /// The asset ORCHESTRATES WORK FLOW — manages the dependency
    /// graph / conditional ordering of work (Airflow DAG executor,
    /// Argo Workflows, Apache NiFi, Control-M flow/in-condition).
    /// Combined with `Schedulable` this is what's commonly called
    /// a "workflow engine".
    Orchestratable,
    /// The asset MANAGES WORKLOAD — handles two related concerns:
    ///
    ///   1. **Placement** — picks which target resource the work
    ///      lands on (host, agent, container slot, HPC partition).
    ///      "Workload" etymologically = *load the work* — onto a
    ///      specific destination.
    ///
    ///   2. **Consumption tracking** — accounts for what the work,
    ///      once running, consumes (CPU, memory, network, disk I/O,
    ///      software-license slots) so future placement decisions
    ///      respect capacity limits and fair-share.
    ///
    /// Examples: Slurm (HPC placement + cgroup accounting),
    /// Kubernetes scheduler (Pod → Node + resource requests/limits),
    /// Mesos, Control-M's job-pool / agent capacity layer, IWA
    /// workstations.
    ///
    /// Distinct from the resources themselves: the destination host
    /// and the consumed CPU/network surface as
    /// `AssetKind::Compute` / `AssetKind::Network` etc. — separate
    /// assets. The WorkloadManageable capability is the LAYER that
    /// allocates / accounts. Combined with `Schedulable` +
    /// `Orchestratable`, this is full "work-automation".
    WorkloadManageable,
}

impl Capability {
    pub fn discoverable() -> Self { Capability::Known(KnownCapability::Discoverable) }
    pub fn extractable() -> Self  { Capability::Known(KnownCapability::Extractable) }
    pub fn emittable() -> Self    { Capability::Known(KnownCapability::Emittable) }
    pub fn protectable() -> Self  { Capability::Known(KnownCapability::Protectable) }
    pub fn transferable() -> Self { Capability::Known(KnownCapability::Transferable) }
    pub fn migratable() -> Self   { Capability::Known(KnownCapability::Migratable) }
    pub fn schedulable() -> Self  { Capability::Known(KnownCapability::Schedulable) }
    pub fn orchestratable() -> Self { Capability::Known(KnownCapability::Orchestratable) }
    pub fn workload_manageable() -> Self {
        Capability::Known(KnownCapability::WorkloadManageable)
    }

    /// Compact string label (matches serde-snake-case for built-ins,
    /// passes through verbatim for `Other`).
    pub fn label(&self) -> String {
        match self {
            Capability::Known(k) => match k {
                KnownCapability::Discoverable => "discoverable".into(),
                KnownCapability::Extractable => "extractable".into(),
                KnownCapability::Emittable => "emittable".into(),
                KnownCapability::Protectable => "protectable".into(),
                KnownCapability::Transferable => "transferable".into(),
                KnownCapability::Migratable => "migratable".into(),
                KnownCapability::Schedulable => "schedulable".into(),
                KnownCapability::Orchestratable => "orchestratable".into(),
                KnownCapability::WorkloadManageable => "workload_manageable".into(),
            },
            Capability::Other(s) => s.clone(),
        }
    }
}

impl From<KnownCapability> for Capability {
    fn from(k: KnownCapability) -> Self { Capability::Known(k) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_capability_serde_round_trip() {
        let c = Capability::extractable();
        let j = serde_json::to_string(&c).unwrap();
        assert_eq!(j, "\"extractable\"");
        let back: Capability = serde_json::from_str(&j).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn other_capability_round_trip() {
        let c = Capability::Other("custom_verb".into());
        let j = serde_json::to_string(&c).unwrap();
        assert_eq!(j, "\"custom_verb\"");
        let back: Capability = serde_json::from_str(&j).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn unknown_string_deserialises_to_other() {
        let back: Capability = serde_json::from_str("\"deployment_specific\"").unwrap();
        assert!(matches!(back, Capability::Other(s) if s == "deployment_specific"));
    }

    #[test]
    fn label_matches_serde_form() {
        assert_eq!(Capability::emittable().label(), "emittable");
        assert_eq!(Capability::Other("x".into()).label(), "x");
    }
}
