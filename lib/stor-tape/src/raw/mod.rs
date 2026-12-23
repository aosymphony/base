//! RAW TAPE — a chain written straight onto tape, without LTFS (user-ruled
//! 2026-10-25: "if tape is concerned the chain data has to be written to
//! the tape; this is possible cause there is allways no update with pack").
//!
//! A pack only ever APPENDS a package; nothing written is updated. That is
//! the one property tape's medium has, so a chain fits it as it is. The
//! pieces, bottom up:
//!
//! - [`drive::TapeDrive`] — the four things a chain needs from a drive:
//!   write data, write a filemark, position to tape file N (or to the end of
//!   data), read sequentially up to the next filemark.
//!   - [`emulated::FileTapeDrive`] — THE FILE-BACKED EMULATION the tests run
//!     on: a directory per cartridge, one file per tape file, the files'
//!     boundaries are the filemarks; append-only like the medium (writing at
//!     file N erases N and everything after it, as a real drive does).
//!   - [`st::StDrive`] — the Linux `st(4)` non-rewinding device
//!     (`/dev/nstN`), positioned with `mt(1)`. Compiled; unit-tested only
//!     where it needs no device.
//! - [`record`] — the ON-TAPE FORMAT: every tape file is one self-describing
//!   record, a 4 KiB header block (magic, kind, key, length, SHA-256) and
//!   the payload. A cartridge begins with its LABEL record.
//! - [`library`] — THE LIBRARY DEFINITIONS (`$AO_HOME/config/tape/
//!   libraries.yaml`, or the file `$AO_TAPE_LIBRARIES` names): which
//!   libraries exist, their driver (`emulated` | `st`), drives, changer and
//!   pools of cartridges. Nothing about a library is hard-coded.
//! - [`keys`] — LTO HARDWARE ENCRYPTION: the key a pool writes with, the
//!   KAD on each record, keys read through secret references
//!   (`$AO_HOME/config/tape/keys.yaml`), rotation and retirement.
//! - [`store::RawTapeStore`] — the `Storage` impl over a POOL: an object
//!   key is appended as a record; the records of one transaction (a
//!   package) become visible together when its COMMIT record — the
//!   transaction's commit file, for a chain the package metadata, written
//!   last — is on tape. The CATALOG (a JSON index on local disk) says where
//!   each committed key is (cartridge, tape file); it is DERIVED: lost, it
//!   is rebuilt by reading the cartridges' headers.
//!
//! Design: `ao-pkmg/docs/md/chain-on-tape.md`.

pub mod drive;
pub mod emulated;
pub mod keys;
pub mod library;
pub mod record;
pub mod st;
pub mod store;

pub use drive::{TapeDrive, TapePos};
pub use emulated::FileTapeDrive;
pub use keys::{KeyDef, TapeKey, TapeKeyDefs, TapeKeys};
pub use library::{LibraryDef, LibraryDefs, PoolDef, TapeDriver};
pub use store::{RawTapeCatalog, RawTapeStore, TxnOf};
