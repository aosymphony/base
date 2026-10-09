//! # base-stor — storage substrate: where a set lives (StorageLocator: POSIX or object store), the archive layout, and the S3 dialect profiles
//!
//! Moved out of ao-pkng's pkng-types (the pkng dissolution, user-ruled
//! 2026-10-08: each operation owns the format of what it produces).

pub mod locator;
pub mod s3_profile;
pub use locator::{ArchiveLayout, StorageLocator};


