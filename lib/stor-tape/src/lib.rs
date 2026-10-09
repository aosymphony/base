//! `pkng-tape` — the **native tape backend**.
//!
//! Tape as a first-class package medium, built from three pieces behind the
//! existing seams (nothing new is invented at the trait layer):
//!
//! - **The tape catalog** ([`catalog::TapeCatalog`]) — a small, human-auditable
//!   JSON artifact recording the library's volumes, **which volume holds each
//!   package**, and the medium-specific **logical-delete flags** (the
//!   architecture's "catalog flag in the tape library's catalog"). The catalog
//!   is the authority the index and the storage backend share.
//! - **Changer control** ([`changer::TapeChanger`]) — load/unload volumes into
//!   drives. [`changer::MtxChanger`] shells the standard `mtx(1)` tool (SCSI
//!   media changers); [`changer::MockChanger`] is the in-memory test double;
//!   [`changer::NoChanger`] is the changerless deployment (volume already in
//!   the drive / VTL).
//! - **Volume I/O via the LTFS mount** — a loaded volume appears as a
//!   filesystem at `<mount-root>/<volume-id>` (LTFS, or any per-volume mount);
//!   [`storage::TapeStorage`] implements the `Storage` trait over that view,
//!   consulting the catalog for placement and the changer for readiness. Raw
//!   `st(4)` block I/O is intentionally out of scope — LTFS is the
//!   interoperable on-tape format.
//!
//! [`chain_index::TapeChainIndex`] implements `ChainIndex` over the same
//! catalog: `enumerate` = the placements, `locate` =
//! `PackageLocation::Tape { library, volume, .. }`, `is_logically_deleted` =
//! the catalog flag, `parent_of` = read the placed package's
//! `package-meta.msgpack` from the volume mount.
//!
//! WORM: tape's write-once nature is the medium's own; `put_object_worm`
//! deliberately errors rather than pretending to enforce it.

#![forbid(unsafe_code)]

pub mod catalog;
pub mod changer;
pub mod chain_index;
pub mod storage;

pub use catalog::{DeletedMarker, TapeCatalog, TapePlacement, TapeVolume};
pub use chain_index::{clear_logical_delete_marker, set_logical_delete_marker, TapeChainIndex};
pub use changer::{ChangerStatus, DriveState, MockChanger, MtxChanger, NoChanger, SlotState, TapeChanger};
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
