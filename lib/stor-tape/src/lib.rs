//! `base-stor-tape` — the **native tape storage backend**.
//!
//! Tape as a first-class package medium, built from three pieces behind the
//! storage seam (nothing new is invented at the trait layer):
//!
//! - **The tape catalog** ([`catalog::TapeCatalog`]) — a small, human-auditable
//!   JSON artifact recording the library's volumes, **which volume holds each
//!   package**, and the medium-specific **logical-delete flags** (the
//!   architecture's "catalog flag in the tape library's catalog"). The catalog
//!   is the authority the chain index (pkmg-tape) and this storage backend share.
//! - **Changer control** ([`changer::TapeChanger`]) — load/unload volumes into
//!   drives. [`changer::MtxChanger`] shells the standard `mtx(1)` tool (SCSI
//!   media changers); [`changer::MockChanger`] is the in-memory test double;
//!   [`changer::NoChanger`] is the changerless deployment (volume already in
//!   the drive / VTL).
//! - **Volume I/O via the LTFS mount** — a loaded volume appears as a
//!   filesystem at `<mount-root>/<volume-id>` (LTFS, or any per-volume mount);
//!   [`storage::TapeStorage`] implements the `Storage` trait over that view,
//!   consulting the catalog for placement and the changer for readiness.
//! - **Raw tape** ([`raw`], 2026-10-25: "if tape is concerned the chain data
//!   has to be written to the tape") — a chain appended straight onto a
//!   pool of cartridges, no LTFS: the drive abstraction (a file-backed
//!   emulation for tests, the Linux `st(4)` drive), the self-describing
//!   on-tape records, the library definitions and [`raw::RawTapeStore`],
//!   the append-only `Storage` whose transactions commit with their last
//!   record.
//!
//! A storage backend of the substrate (2026-10-12): emit's fan-out writes a
//! package copy to tape through it, and pkmg-tape's `TapeChainIndex` reads the
//! same catalog — neither owns the medium.
//!
//! WORM: tape's write-once nature is the medium's own; `put_object_worm`
//! deliberately errors rather than pretending to enforce it.

#![forbid(unsafe_code)]

pub mod catalog;
pub mod changer;
pub mod raw;
pub mod storage;
#[cfg(test)]
mod prim_roots_diff;

pub use catalog::{DeletedMarker, TapeCatalog, TapePlacement, TapeVolume};
pub use changer::{ensure_loaded, ChangerStatus, DriveState, MockChanger, MtxChanger, NoChanger, SlotState, TapeChanger};
pub use storage::TapeStorage;

use thiserror::Error;

/// Errors from the tape backend (catalog, changer, or volume I/O).
#[derive(Debug, Error)]
pub enum TapeError {
    #[error("catalog {path}: {msg}")]
    Catalog { path: String, msg: String },
    #[error("changer: {0}")]
    Changer(String),
    #[error("volume {volume}: {msg}")]
    Volume { volume: String, msg: String },
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}
