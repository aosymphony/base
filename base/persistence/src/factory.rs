//! # Backend factory contract
//!
//! Defines the [`BackendFactory`] trait that driver crates
//! implement to construct concrete backend instances from a
//! [`Backend`] config value.
//!
//! ## Why a trait
//!
//! Each driver crate has a different concrete output type:
//!
//! | Driver crate         | Output                  |
//! |----------------------|-------------------------|
//! | `kv-embedded`        | `Box<dyn KvStore>` (redb-backed)  |
//! | `kv-tikv`            | `Box<dyn KvStore>` (TiKV-backed)  |
//! | `wge-persist`        | `Arc<PostgresBackend>` (sqlx pool, when Phase 2 lands)  |
//! | (future) `obs-store` | `GreptimeClient`        |
//!
//! The trait is parameterised by the output type so each driver
//! gets to keep its own concrete shape; consumers that want to
//! handle multiple backends pick the right factory at config
//! time (typically by reading [`PersistenceConfig::mode`] and
//! [`Backend::kind()`]).
//!
//! ## Implementer pattern
//!
//! A driver crate that wants to participate adds a small impl
//! struct + trait impl:
//!
//! ```ignore
//! use base_persistence::{Backend, BackendKind, BackendFactory};
//! use foundation_kv_embedded::EmbeddedKv;
//!
//! pub struct EmbeddedKvFactory;
//!
//! impl BackendFactory<EmbeddedKv> for EmbeddedKvFactory {
//!     type Error = foundation_kv_embedded::OpenError;
//!     fn supports(&self, kind: BackendKind) -> bool {
//!         matches!(kind, BackendKind::Redb | BackendKind::RocksDb | BackendKind::File)
//!     }
//!     fn create(&self, backend: &Backend) -> Result<EmbeddedKv, Self::Error> {
//!         match backend {
//!             Backend::Redb { path } => EmbeddedKv::open_redb(path),
//!             Backend::RocksDb { path } => EmbeddedKv::open_rocksdb(path),
//!             Backend::File { path } => EmbeddedKv::open_file(path),
//!             _ => Err(foundation_kv_embedded::OpenError::UnsupportedKind(backend.kind())),
//!         }
//!     }
//! }
//! ```
//!
//! Driver crates that don't want to depend on this crate can
//! expose a free function `make_<thing>(backend: &Backend)`
//! with the same shape — the trait is opt-in, not mandatory.

use crate::{Backend, BackendKind};

/// Construct a concrete backend instance from a [`Backend`] config
/// value. Each driver crate implements this with `O` set to that
/// driver's concrete output type.
///
/// The factory is `&self`-receiving (rather than `Self::create`
/// being a static method) so registries can hold heterogeneous
/// factories as `Box<dyn BackendFactory<O>>` for whatever common
/// `O` they care about.
pub trait BackendFactory<O> {
    /// Driver-specific construction error.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Whether this factory can construct an instance for the
    /// given [`BackendKind`].
    fn supports(&self, kind: BackendKind) -> bool;

    /// Construct an instance from the operator's [`Backend`] config.
    /// Implementations should return an error if `backend.kind()`
    /// is not in the set returned by [`Self::supports`] — but
    /// it's the caller's responsibility to check `supports()`
    /// first when dispatching across multiple factories.
    fn create(&self, backend: &Backend) -> Result<O, Self::Error>;
}

/// A no-op factory useful for tests. Always reports `supports() ==
/// false` and returns the default value of the output type when
/// `create()` is called (panics in debug if `O: !Default`).
///
/// In production, prefer a real driver factory; this is a
/// `Default`-tied stub for unit tests that exercise dispatch logic
/// without constructing actual backends.
pub struct NoopFactory<O>(std::marker::PhantomData<O>);

impl<O> NoopFactory<O> {
    pub fn new() -> Self {
        Self(std::marker::PhantomData)
    }
}

impl<O> Default for NoopFactory<O> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, thiserror::Error)]
#[error("noop factory cannot construct backends ({0:?})")]
pub struct NoopFactoryError(pub BackendKind);

impl<O: Default> BackendFactory<O> for NoopFactory<O> {
    type Error = NoopFactoryError;
    fn supports(&self, _kind: BackendKind) -> bool {
        false
    }
    fn create(&self, backend: &Backend) -> Result<O, Self::Error> {
        Err(NoopFactoryError(backend.kind()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal concrete impl used to verify the trait shape
    /// compiles and behaves as documented. Each real driver
    /// crate implements its own version with its own Output.
    struct DummyFactory;

    #[derive(Debug)]
    struct DummyOutput(BackendKind);

    #[derive(Debug, thiserror::Error)]
    #[error("dummy factory got unsupported kind {0:?}")]
    struct DummyError(BackendKind);

    impl BackendFactory<DummyOutput> for DummyFactory {
        type Error = DummyError;
        fn supports(&self, kind: BackendKind) -> bool {
            matches!(kind, BackendKind::Redb | BackendKind::RocksDb)
        }
        fn create(&self, backend: &Backend) -> Result<DummyOutput, Self::Error> {
            if !self.supports(backend.kind()) {
                return Err(DummyError(backend.kind()));
            }
            Ok(DummyOutput(backend.kind()))
        }
    }

    #[test]
    fn factory_constructs_supported_backend() {
        let f = DummyFactory;
        assert!(f.supports(BackendKind::Redb));
        let backend = Backend::Redb { path: "/tmp/x".into() };
        let out = f.create(&backend).unwrap();
        assert!(matches!(out.0, BackendKind::Redb));
    }

    #[test]
    fn factory_rejects_unsupported_backend() {
        let f = DummyFactory;
        assert!(!f.supports(BackendKind::Postgres));
        let backend = Backend::Postgres { url: "postgresql://x".into() };
        let err = f.create(&backend).unwrap_err();
        assert_eq!(format!("{err}"),
            "dummy factory got unsupported kind Postgres");
    }

    #[test]
    fn noop_factory_reports_unsupported_for_everything() {
        let f: NoopFactory<i32> = NoopFactory::new();
        for kind in [
            BackendKind::InMemory, BackendKind::File, BackendKind::Redb,
            BackendKind::Postgres, BackendKind::Tikv, BackendKind::Greptimedb,
        ] {
            assert!(!f.supports(kind));
        }
    }

    #[test]
    fn noop_factory_create_returns_error() {
        let f: NoopFactory<i32> = NoopFactory::new();
        let backend = Backend::Redb { path: "/tmp/x".into() };
        let err = f.create(&backend).unwrap_err();
        assert_eq!(err.0, BackendKind::Redb);
    }

    #[test]
    fn factory_can_be_held_via_dyn() {
        // Verify `Box<dyn BackendFactory<O>>` is object-safe.
        let f: Box<dyn BackendFactory<DummyOutput, Error = DummyError>> =
            Box::new(DummyFactory);
        let backend = Backend::Redb { path: "/tmp/x".into() };
        assert!(f.supports(BackendKind::Redb));
        let _ = f.create(&backend).unwrap();
    }
}
