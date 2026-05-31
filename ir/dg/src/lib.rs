//! # ir-dg — directed-graph workflow IR (DAG + DGS).
//!
//! The execution-free definition types for the two directed-graph
//! workflow topologies:
//!
//! - **DAG** — directed *acyclic* graph; dependency-ordered pipelines.
//! - **DGS** — directed graph *with state*; cycles permitted (retry
//!   loops, DR orchestration).
//!
//! DAG and DGS share one node/edge model, so they live in one crate:
//! [`graph`] (the shared `Node`/`Edge` model + `DagDef` + `DgsDef` +
//! the `WorkflowGraph` umbrella enum), [`workload`] (resource-pool
//! definitions), and [`outcome`] (`NodeOutcome`).
//!
//! Split out of `wge-lib-engine-orc` so `tfm` / `emt` / `dsc`
//! adapters can depend on the definitions without the executors.
//! The Petri IR is the sibling crate `ir-petri`.
#![forbid(unsafe_code)]

pub mod graph;
pub mod outcome;
pub mod workload;
