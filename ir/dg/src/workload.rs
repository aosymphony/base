//! Resource-pool definitions for workflow-level workload admission.
//!
//! These are the *definition* types only — the admission-gate logic
//! (`WorkloadGate`, `Admission`, `Reservation`, …) stays in
//! `wge-lib-engine-orc`, which re-exports these types.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A shared resource pool declared at the workflow level.
///
/// ```yaml
/// resource_pools:
///   - name: storage_fabric_a
///     capacity:
///       bandwidth_mbps: 10000
///   - name: oracle_rman_channels
///     capacity:
///       channels: 4
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourcePool {
    pub name: String,
    /// Named capacities. Keys are arbitrary dimension names
    /// (bandwidth_mbps, iops, channels, memory_gb, etc.).
    /// Values are the total available amount.
    pub capacity: HashMap<String, f64>,
}

/// What a single node requires from resource pools.
///
/// ```yaml
/// nodes:
///   - id: backup_primary
///     pool_requirements:
///       storage_fabric_a:
///         bandwidth_mbps: 500
/// ```
///
/// Outer key = pool name, inner map = dimension → amount.
pub type PoolRequirements = HashMap<String, HashMap<String, f64>>;

/// Runner-specific resource declarations passed through verbatim.
///
/// ```yaml
/// runner_resources:
///   slurm:
///     gres: "bandwidth:500"
///     mem: "4G"
///   htcondor:
///     request_memory: "4096"
/// ```
pub type RunnerResources = HashMap<String, HashMap<String, String>>;
