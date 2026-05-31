//! `walker-filesystems-of-storage` — enumerates the filesystems
//! (volumes / exports) on a storage array or appliance.
//!
//! Storage-array enumeration is **per-vendor** — NetApp ONTAP,
//! Pure, Hitachi HNAS, Huawei, … each expose a different REST API.
//! A single generic walker cannot do it; this needs a per-vendor
//! sub-family (`walkers/fs/filesystems-of-storage/<vendor>/`),
//! mirroring the per-vendor adapters in `dsc/lib/systems/stor/*`.
//!
//! Phase 2: not implemented — `walk` yields a single
//! `WalkError::NotImplemented`.
#![forbid(unsafe_code)]

use futures::StreamExt;
use walkers_fs_core::{FilesystemEntry, ItemStream, Storage, WalkError, Walker};

/// Walks a [`Storage`] array, yielding its [`FilesystemEntry`] volumes.
#[derive(Debug, Default, Clone, Copy)]
pub struct FilesystemsOfStorage;

impl Walker for FilesystemsOfStorage {
    type Input = Storage;
    type Item = FilesystemEntry;

    fn walk(&self, _input: Storage) -> ItemStream<FilesystemEntry> {
        futures::stream::iter(vec![Err(WalkError::NotImplemented)]).boxed()
    }
}
