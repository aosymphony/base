//! Error types for the asset engine.

use thiserror::Error;

pub type AssetResult<T> = Result<T, AssetError>;

#[derive(Debug, Error)]
pub enum AssetError {
    #[error("asset not found: {0}")]
    NotFound(String),

    #[error("asset already exists: {0}")]
    AlreadyExists(String),

    #[error("invalid identity key: {0}")]
    InvalidIdentity(String),

    #[error("invalid asset kind: {0}")]
    InvalidKind(String),

    #[error("invalid relationship: {from} -> {to} ({reason})")]
    InvalidRelationship {
        from: String,
        to: String,
        reason: String,
    },

    #[error("cannot merge non-equivalent identities: {a} and {b}")]
    MergeConflict { a: String, b: String },

    #[error("serialization error: {0}")]
    Serialization(String),

    #[error("deserialization error: {0}")]
    Deserialization(String),

    #[error("query error: {0}")]
    Query(String),

    #[error("storage backend error: {0}")]
    Backend(String),

    #[error("validation error: {0}")]
    Validation(String),

    #[error("internal error: {0}")]
    Internal(String),
}

impl From<rmp_serde::encode::Error> for AssetError {
    fn from(e: rmp_serde::encode::Error) -> Self {
        AssetError::Serialization(e.to_string())
    }
}

impl From<rmp_serde::decode::Error> for AssetError {
    fn from(e: rmp_serde::decode::Error) -> Self {
        AssetError::Deserialization(e.to_string())
    }
}

impl From<serde_json::Error> for AssetError {
    fn from(e: serde_json::Error) -> Self {
        AssetError::Serialization(e.to_string())
    }
}
