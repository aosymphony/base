//! `walker-objects-of-object-storage` — enumerates the objects in
//! an object-storage bucket.
//!
//! Object enumeration is **per-vendor and credentialed** — S3 (and
//! S3-compatible: MinIO, FlashBlade, …), Azure Blob, GCS each need
//! their own auth scheme and listing API. A single generic walker
//! cannot do it; this needs a per-vendor sub-family
//! (`walkers/fs/objects-of-object-storage/<vendor>/`) plus a
//! credentialed `ObjectStorage` target. Real listing logic already
//! exists in `foundation/objstor/walker/{s3,azure-blob}` and can be
//! ported.
//!
//! Phase 2: not implemented — `walk` yields a single
//! `WalkError::NotImplemented`.
#![forbid(unsafe_code)]

use futures::StreamExt;
use walkers_fs_core::{ItemStream, ObjectEntry, ObjectStorage, WalkError, Walker};

/// Walks an [`ObjectStorage`] bucket, yielding its [`ObjectEntry`] objects.
#[derive(Debug, Default, Clone, Copy)]
pub struct ObjectsOfObjectStorage;

impl Walker for ObjectsOfObjectStorage {
    type Input = ObjectStorage;
    type Item = ObjectEntry;

    fn walk(&self, _input: ObjectStorage) -> ItemStream<ObjectEntry> {
        futures::stream::iter(vec![Err(WalkError::NotImplemented)]).boxed()
    }
}
