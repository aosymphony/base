//! The storage READ/reference side — the `Storage` backend trait with
//! its POSIX (NFS-aware commit/copy strategies) and S3-compatible
//! (hand-rolled SigV4) implementations, plus filesystem-flavor
//! detection.
//!
//! Split out of `pkng-retention-storage` per the open-core carve
//! (`ao-ao/docs/md/open-core-carve-plan.md` §1.2): this crate is the open
//! half — the interface and the reference backends every reader and
//! packer speaks through. The WORM *vocabulary* (`WormMode`/`WormLock`
//! and the defaulted `put_object_worm` trait method) stays on the
//! trait deliberately: S3 object-lock is a public API and the
//! interface is interoperability, not moat. Retention POLICY — tiers,
//! lifecycles, transitions, enforcement — lives in
//! `pkng-retention-storage`, which depends on this crate and
//! re-exports it for compatibility.

#![forbid(unsafe_code)]

pub mod aio;
pub mod azure;
pub mod backend;
pub mod commit;
pub mod crypt;
pub mod detect;
pub mod factory;
pub mod gcs;
pub mod memory;
pub mod observe;
pub mod s3;
mod web;

pub use aio::AsyncStorage;
pub use azure::{AzureAuth, AzureBlobStorage, AzureConfig};
pub use backend::{ObjectLock, ObjectVersion, PosixStorage, PrefixedStorage, Storage, StorageError, StorageStats, WormLock, WormMode};
pub use crypt::{EncryptedStorage, KeyProvider, StaticKeys};
pub use factory::{parse_url, StorageFactory};
pub use gcs::{GcsAuth, GcsConfig, GcsStorage};
pub use memory::MemStorage;
pub use observe::{ObservedStorage, OpRecord, StorageMetrics, StorageObserver, StorageOp};
pub use s3::object::{ObjectHead, PutOutcome};
pub use s3::{ObjectInfo, S3Config, S3Storage, ServerSideEncryption};
pub use stor_ioc::PosixFsFlavor;
