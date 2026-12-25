//! THE STORAGE FACTORY — a [`Storage`] from a persistence config value or a URL.
//!
//! One place turns the persistence vocabulary (`base_persistence::Backend`,
//! `PersistenceConfig`) into a live backend for the object-store kinds base
//! ships:
//!
//! | Backend / URL | Storage |
//! |---|---|
//! | `in_memory`, `mem://` | [`MemStorage`] |
//! | `file { path }`, `file:///abs/path`, `/abs/path` | [`PosixStorage`] (filesystem flavor detected) |
//! | `s3 { endpoint, bucket, region }`, `s3://bucket/prefix?endpoint=…&region=…&profile=…&path_style=…` | [`S3Storage`] |
//! | `azure_blob { account, container }`, `azblob://container/prefix?account=…&endpoint=…` | [`AzureBlobStorage`] |
//! | `gs://bucket/prefix?endpoint=…` (`custom { kind_id: gcs }`) | [`GcsStorage`] |
//! | `custom { kind_id: s3 \| azure_blob \| gcs \| file \| mem, params }` | as above, every parameter by name |
//!
//! A path after the bucket (`s3://bucket/ao/pkgm`) or a `prefix` parameter
//! wraps the store in a [`PrefixedStorage`].
//!
//! S3 credentials are never part of the value: they are references in the
//! fleet's one grammar (`env:`, `file:`, `vault:`, `safe://`), by default
//! `env:AWS_ACCESS_KEY_ID` and `env:AWS_SECRET_ACCESS_KEY`
//! ([`StorageFactory::with_s3_credentials`], or the parameters
//! `access_key_ref` / `secret_key_ref`).
//!
//! Encryption at rest: `sse=AES256|aws:kms[:<key id>]` asks an S3 store to
//! encrypt; `encryption_key_ref=<reference>` (any kind) encrypts on the
//! client before the store sees a byte ([`crate::crypt::EncryptedStorage`]).
//!
//! Azure Blob authorises by `sas_ref`, `token_ref` (Entra ID bearer) or
//! `key_ref` (the account key; default `env:AZURE_STORAGE_KEY`). GCS
//! authorises by `token_ref`, `credentials_file` (a service account key;
//! default `$GOOGLE_APPLICATION_CREDENTIALS`), `auth=metadata` (the VM's
//! account) or `auth=anonymous`; with none of them named and no
//! `GOOGLE_APPLICATION_CREDENTIALS`, the metadata server.
//!
//! The database and KV kinds (`redb`, `postgres`, `tikv`, …) are built by
//! their driver crates through the same [`BackendFactory`] trait; this
//! factory says `supports() == false` for them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base_persistence::factory::BackendFactory;
use base_persistence::{default_kind, Backend, BackendKind, PackageId, PersistenceConfig};

use crate::backend::{PosixStorage, PrefixedStorage, Storage, StorageError};
use crate::azure::{AzureAuth, AzureBlobStorage, AzureConfig};
use crate::gcs::{GcsAuth, GcsConfig, GcsStorage};
use crate::memory::MemStorage;
use crate::s3::{S3Config, S3Storage};

/// How the factory reads the environment (injectable for tests).
pub type EnvFn = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The default reference of the S3 access key id.
pub const DEFAULT_S3_ACCESS_KEY_REF: &str = "env:AWS_ACCESS_KEY_ID";
/// The default reference of the S3 secret access key.
pub const DEFAULT_S3_SECRET_KEY_REF: &str = "env:AWS_SECRET_ACCESS_KEY";

/// Builds storage backends from config values and URLs.
#[derive(Clone)]
pub struct StorageFactory {
    env: EnvFn,
    access_key_ref: String,
    secret_key_ref: String,
    s3_client: Option<reqwest::blocking::Client>,
}

impl Default for StorageFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl StorageFactory {
    /// The process environment, the default credential references.
    pub fn new() -> Self {
        Self { env: Arc::new(|k: &str| std::env::var(k).ok()), access_key_ref: DEFAULT_S3_ACCESS_KEY_REF.into(), secret_key_ref: DEFAULT_S3_SECRET_KEY_REF.into(), s3_client: None }
    }

    /// Read the environment through `env` (references and safe's resolver too).
    pub fn with_env(mut self, env: EnvFn) -> Self {
        self.env = env;
        self
    }

    /// The S3 credentials as references (`env:…`, `file:…`, `vault:…`, `safe://…`).
    pub fn with_s3_credentials(mut self, access_key_ref: impl Into<String>, secret_key_ref: impl Into<String>) -> Self {
        self.access_key_ref = access_key_ref.into();
        self.secret_key_ref = secret_key_ref.into();
        self
    }

    /// Use this HTTP client for S3 (tests against a mock server).
    pub fn with_s3_client(mut self, client: reqwest::blocking::Client) -> Self {
        self.s3_client = Some(client);
        self
    }

    /// The kinds this factory builds.
    pub fn kinds() -> &'static [&'static str] {
        &["in_memory", "file", "s3", "azure_blob", "gcs"]
    }

    /// A backend from a persistence `Backend` value.
    pub fn open(&self, backend: &Backend) -> Result<Box<dyn Storage>, StorageError> {
        match backend {
            Backend::InMemory => Ok(Box::new(MemStorage::new())),
            Backend::File { path } => self.posix(path),
            Backend::S3 { endpoint, bucket, region } => {
                let mut p = BTreeMap::new();
                p.insert("endpoint".to_string(), endpoint.clone());
                p.insert("bucket".to_string(), bucket.clone());
                p.insert("region".to_string(), region.clone());
                self.s3(&p)
            }
            Backend::AzureBlob { account, container } => {
                let mut p = BTreeMap::new();
                p.insert("account".to_string(), account.clone());
                p.insert("container".to_string(), container.clone());
                self.azure(&p)
            }
            Backend::Custom { kind_id, params } => {
                let store = self.custom(kind_id, params)?;
                self.encrypted(store, params)
            }
            other => Err(StorageError::Backend(format!(
                "persistence backend {:?} is no object store base builds (base builds: {}); its driver crate builds it",
                other.kind().id(),
                Self::kinds().join(", ")
            ))),
        }
    }

    /// A backend from a URL: `mem://`, `file:///abs/path`, `/abs/path`,
    /// `s3://bucket[/prefix]?endpoint=…&region=…&profile=…&path_style=…`.
    pub fn open_url(&self, url: &str) -> Result<Box<dyn Storage>, StorageError> {
        self.open(&parse_url(url)?)
    }

    /// The backend of `package` under `cfg`: the config's backend when it
    /// names one, else the package's default kind for the mode
    /// ([`default_kind`]) — `file` under `local_root`, `in_memory` in memory.
    /// A networked default (S3) needs its endpoint in the config.
    pub fn open_config(&self, cfg: &PersistenceConfig, package: PackageId, local_root: &Path) -> Result<Box<dyn Storage>, StorageError> {
        if let Some(b) = &cfg.backend {
            return self.open(b);
        }
        match default_kind(package, cfg.mode) {
            Some(BackendKind::InMemory) => Ok(Box::new(MemStorage::new())),
            Some(BackendKind::File) => self.posix(local_root),
            Some(k) => Err(StorageError::Backend(format!(
                "the default backend of this package in mode {:?} is {}: name it with its endpoint in [persistence.backend]",
                cfg.mode,
                k.id()
            ))),
            None => Err(StorageError::Backend(format!("package {package:?} keeps no state in mode {:?}", cfg.mode))),
        }
    }

    fn posix(&self, path: &Path) -> Result<Box<dyn Storage>, StorageError> {
        if !path.is_absolute() {
            return Err(StorageError::Backend(format!("a file backend needs an absolute path (got {})", path.display())));
        }
        Ok(Box::new(PosixStorage::new(path.to_path_buf())?))
    }

    fn custom(&self, kind_id: &str, params: &BTreeMap<String, String>) -> Result<Box<dyn Storage>, StorageError> {
        let store: Box<dyn Storage> = match kind_id {
            "s3" => return self.s3(params),
            "azure_blob" | "azblob" => return self.azure(params),
            "gcs" | "gs" => return self.gcs(params),
            "file" | "posix" => {
                let path = params.get("path").ok_or_else(|| StorageError::Backend("a file backend needs `path`".into()))?;
                self.posix(Path::new(path))?
            }
            "in_memory" | "mem" | "memory" => Box::new(MemStorage::new()),
            other => return Err(StorageError::Backend(format!("unknown storage kind {other:?} (base builds: {})", Self::kinds().join(", ")))),
        };
        Ok(prefixed(store, params))
    }

    fn s3(&self, p: &BTreeMap<String, String>) -> Result<Box<dyn Storage>, StorageError> {
        let need = |k: &str| p.get(k).filter(|v| !v.is_empty()).cloned().ok_or_else(|| StorageError::Backend(format!("an s3 backend needs `{k}`")));
        let bucket = need("bucket")?;
        let region = p.get("region").filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| "us-east-1".into());
        let endpoint = p.get("endpoint").filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| format!("https://s3.{region}.amazonaws.com"));
        let path_style = match p.get("path_style").map(String::as_str) {
            None | Some("") | Some("true") | Some("1") => true,
            Some("false") | Some("0") => false,
            Some(v) => return Err(StorageError::Backend(format!("path_style must be true or false (got {v:?})"))),
        };
        let access = self.secret(p.get("access_key_ref").map(String::as_str).unwrap_or(&self.access_key_ref), "the S3 access key id")?;
        let secret = self.secret(p.get("secret_key_ref").map(String::as_str).unwrap_or(&self.secret_key_ref), "the S3 secret access key")?;
        let config = S3Config { endpoint, region, access_key_id: access, secret_access_key: secret, bucket, path_style, profile: p.get("profile").cloned().unwrap_or_default() };
        let mut store = match &self.s3_client {
            Some(c) => S3Storage::with_client(config, c.clone()),
            None => S3Storage::new(config)?,
        };
        if let Some(sse) = p.get("sse").filter(|v| !v.is_empty()) {
            store = store.with_server_side_encryption(crate::s3::ServerSideEncryption::parse(sse)?);
        }
        Ok(prefixed(Box::new(store), p))
    }

    /// `encryption_key_ref` (a 32-byte KEK, hex or base64, by reference) wraps
    /// the store in client-side envelope encryption; `encryption_key_id`
    /// names the KEK in each object's header (default `default`).
    fn encrypted(&self, store: Box<dyn Storage>, p: &BTreeMap<String, String>) -> Result<Box<dyn Storage>, StorageError> {
        let Some(r) = p.get("encryption_key_ref").filter(|r| !r.is_empty()) else { return Ok(store) };
        let kek = crate::crypt::parse_kek(&self.secret(r, "the storage encryption key")?)?;
        let id = p.get("encryption_key_id").cloned().unwrap_or_else(|| "default".into());
        Ok(Box::new(crate::crypt::EncryptedStorage::new(store, Arc::new(crate::crypt::StaticKeys::new(id, kek)))))
    }

    fn azure(&self, p: &BTreeMap<String, String>) -> Result<Box<dyn Storage>, StorageError> {
        let need = |k: &str| p.get(k).filter(|v| !v.is_empty()).cloned().ok_or_else(|| StorageError::Backend(format!("an azure_blob backend needs `{k}`")));
        let (account, container) = (need("account")?, need("container")?);
        let auth = if let Some(r) = p.get("sas_ref") {
            AzureAuth::Sas(self.secret(r, "the Azure SAS token")?)
        } else if let Some(r) = p.get("token_ref") {
            AzureAuth::Bearer(self.secret(r, "the Azure access token")?)
        } else {
            AzureAuth::SharedKey(self.secret(p.get("key_ref").map(String::as_str).unwrap_or("env:AZURE_STORAGE_KEY"), "the Azure storage account key")?)
        };
        let cfg = AzureConfig { account, container, endpoint: p.get("endpoint").cloned().unwrap_or_default(), auth };
        let store = match &self.s3_client {
            Some(c) => AzureBlobStorage::with_client(cfg, c.clone())?,
            None => AzureBlobStorage::new(cfg)?,
        };
        Ok(prefixed(Box::new(store), p))
    }

    fn gcs(&self, p: &BTreeMap<String, String>) -> Result<Box<dyn Storage>, StorageError> {
        let bucket = p.get("bucket").filter(|v| !v.is_empty()).cloned().ok_or_else(|| StorageError::Backend("a gcs backend needs `bucket`".into()))?;
        let auth = if let Some(r) = p.get("token_ref") {
            GcsAuth::Token(self.secret(r, "the GCS access token")?)
        } else if p.get("auth").map(String::as_str) == Some("anonymous") {
            GcsAuth::Anonymous
        } else if p.get("auth").map(String::as_str) == Some("metadata") {
            GcsAuth::MetadataServer { url: String::new() }
        } else if let Some(f) = p.get("credentials_file").cloned().or_else(|| (self.env)("GOOGLE_APPLICATION_CREDENTIALS").filter(|v| !v.is_empty())) {
            let json = fndn_prim::secret::secret_text(Path::new(&f)).map_err(|e| StorageError::Backend(format!("the GCS service account key: {e}")))?;
            GcsAuth::from_service_account_json(&json)?
        } else {
            GcsAuth::MetadataServer { url: String::new() }
        };
        let cfg = GcsConfig { bucket, endpoint: p.get("endpoint").cloned().unwrap_or_default(), auth };
        let store = match &self.s3_client {
            Some(c) => GcsStorage::with_client(cfg, c.clone())?,
            None => GcsStorage::new(cfg)?,
        };
        Ok(prefixed(Box::new(store), p))
    }

    fn secret(&self, reference: &str, what: &str) -> Result<String, StorageError> {
        let r = fndn_prim::secret::SecretRef::parse(reference).map_err(|e| StorageError::Backend(format!("{what}: {e}")))?;
        let env = self.env.clone();
        let get = move |k: &str| env(k);
        let ctx = fndn_prim::secret::Resolver { env: &get, roots: fndn_prim::place::Roots::here() };
        let s = r.resolve_with(&ctx, "base", "object store credentials").map_err(|e| StorageError::Backend(format!("{what} ({}): {e}", r.shown())))?;
        s.text().map(str::to_string).ok_or_else(|| StorageError::Backend(format!("{what} ({}): not UTF-8 text", r.shown())))
    }
}

fn prefixed(store: Box<dyn Storage>, p: &BTreeMap<String, String>) -> Box<dyn Storage> {
    match p.get("prefix").map(|s| s.trim_matches('/')).filter(|s| !s.is_empty()) {
        Some(prefix) => Box::new(PrefixedStorage::new(store, prefix)),
        None => store,
    }
}

impl BackendFactory<Box<dyn Storage>> for StorageFactory {
    type Error = StorageError;

    fn supports(&self, kind: BackendKind) -> bool {
        match kind {
            BackendKind::InMemory | BackendKind::File | BackendKind::S3 | BackendKind::AzureBlob => true,
            BackendKind::Custom(id) => matches!(id.as_str(), "s3" | "azure_blob" | "azblob" | "gcs" | "gs" | "file" | "posix" | "in_memory" | "mem" | "memory"),
            _ => false,
        }
    }

    fn create(&self, backend: &Backend) -> Result<Box<dyn Storage>, StorageError> {
        self.open(backend)
    }
}

/// A storage URL as the persistence value it names (`Backend::InMemory`,
/// `Backend::File`, or `Backend::Custom` with every URL parameter).
pub fn parse_url(url: &str) -> Result<Backend, StorageError> {
    let u = url.trim();
    if u.starts_with('/') {
        return Ok(Backend::File { path: PathBuf::from(u) });
    }
    let (scheme, rest) = u.split_once("://").ok_or_else(|| StorageError::Backend(format!("not a storage URL: {u:?} (mem://, file:///path, s3://bucket)")))?;
    let (body, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut params: BTreeMap<String, String> = BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        params.insert(pct_decode(k), pct_decode(v));
    }
    match scheme {
        "mem" | "memory" if params.is_empty() => Ok(Backend::InMemory),
        "mem" | "memory" => Ok(Backend::Custom { kind_id: "in_memory".into(), params }),
        "file" => {
            if !body.starts_with('/') {
                return Err(StorageError::Backend(format!("file URL needs an absolute path: file:///… (got {u:?})")));
            }
            if params.is_empty() {
                return Ok(Backend::File { path: PathBuf::from(pct_decode(body)) });
            }
            params.insert("path".into(), pct_decode(body));
            Ok(Backend::Custom { kind_id: "file".into(), params })
        }
        "s3" => {
            let (bucket, prefix) = body.split_once('/').unwrap_or((body, ""));
            if bucket.is_empty() {
                return Err(StorageError::Backend(format!("s3 URL needs a bucket: s3://bucket[/prefix] (got {u:?})")));
            }
            params.insert("bucket".into(), bucket.to_string());
            if !prefix.trim_matches('/').is_empty() {
                params.insert("prefix".into(), pct_decode(prefix));
            }
            Ok(Backend::Custom { kind_id: "s3".into(), params })
        }
        "azblob" | "gs" => {
            let (top, prefix) = body.split_once('/').unwrap_or((body, ""));
            if top.is_empty() {
                return Err(StorageError::Backend(format!("{scheme} URL needs a {}: {scheme}://name[/prefix] (got {u:?})", if scheme == "gs" { "bucket" } else { "container" })));
            }
            params.insert(if scheme == "gs" { "bucket" } else { "container" }.into(), top.to_string());
            if !prefix.trim_matches('/').is_empty() {
                params.insert("prefix".into(), pct_decode(prefix));
            }
            Ok(Backend::Custom { kind_id: if scheme == "gs" { "gcs" } else { "azure_blob" }.into(), params })
        }
        other => Err(StorageError::Backend(format!("unknown storage URL scheme {other:?} (mem, file, s3, azblob, gs)"))),
    }
}

fn pct_decode(s: &str) -> String {
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base_persistence::PersistenceMode;

    fn env_of(pairs: &[(&str, &str)]) -> EnvFn {
        let m: BTreeMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Arc::new(move |k: &str| m.get(k).cloned())
    }

    fn tmp(label: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("ao-stor-factory-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn urls_parse_to_backends() {
        assert_eq!(parse_url("mem://").unwrap(), Backend::InMemory);
        assert_eq!(parse_url("/data/ao").unwrap(), Backend::File { path: "/data/ao".into() });
        assert_eq!(parse_url("file:///data/a%20b").unwrap(), Backend::File { path: "/data/a b".into() });
        let Backend::Custom { kind_id, params } = parse_url("s3://chains/ao/pkgm?endpoint=http://rgw:8080&region=eu&profile=rgw").unwrap() else { panic!() };
        assert_eq!(kind_id, "s3");
        assert_eq!(params["bucket"], "chains");
        assert_eq!(params["prefix"], "ao/pkgm");
        assert_eq!(params["endpoint"], "http://rgw:8080");
        assert_eq!(params["profile"], "rgw");
        let Backend::Custom { kind_id, params } = parse_url("azblob://cont/x?account=acct").unwrap() else { panic!() };
        assert_eq!((kind_id.as_str(), params["container"].as_str(), params["prefix"].as_str(), params["account"].as_str()), ("azure_blob", "cont", "x", "acct"));
        let Backend::Custom { kind_id, params } = parse_url("gs://bkt").unwrap() else { panic!() };
        assert_eq!((kind_id.as_str(), params["bucket"].as_str()), ("gcs", "bkt"));
        for bad in ["s3://", "gs://", "azblob://", "file://rel/x", "ftp://x", "nothing"] {
            assert!(parse_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn memory_and_file_round_trip() {
        let f = StorageFactory::new();
        let m = f.open_url("mem://").unwrap();
        m.put_object("k", b"v").unwrap();
        assert_eq!(m.get_object("k").unwrap().as_deref(), Some(&b"v"[..]));
        let root = tmp("file");
        let p = f.open_url(&format!("file://{}", root.display())).unwrap();
        p.put_object("a/b", b"x").unwrap();
        assert!(root.join("a/b").is_file());
        assert!(f.open(&Backend::File { path: "relative".into() }).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn s3_from_url_signs_with_referenced_credentials_and_keeps_the_prefix() {
        let mut server = mockito::Server::new();
        let m = server
            .mock("PUT", "/chains/ao/pkgm/obj")
            .match_header("authorization", mockito::Matcher::Regex("^AWS4-HMAC-SHA256 Credential=AKIDTEST/".into()))
            .with_status(200)
            .create();
        let f = StorageFactory::new().with_env(env_of(&[("MY_AK", "AKIDTEST"), ("MY_SK", "sk")])).with_s3_credentials("env:MY_AK", "env:MY_SK");
        let s = f.open_url(&format!("s3://chains/ao/pkgm?endpoint={}&region=eu-central-1", server.url())).unwrap();
        s.put_object("obj", b"data").unwrap();
        m.assert();
    }

    #[test]
    fn s3_without_credentials_is_refused_by_name_never_by_value() {
        let f = StorageFactory::new().with_env(env_of(&[]));
        let e = f.open(&Backend::S3 { endpoint: "http://127.0.0.1:9".into(), bucket: "b".into(), region: "r".into() }).err().unwrap().to_string();
        assert!(e.contains("env:AWS_ACCESS_KEY_ID"), "{e}");
        let f = StorageFactory::new().with_env(env_of(&[("AWS_ACCESS_KEY_ID", "a"), ("AWS_SECRET_ACCESS_KEY", "s")]));
        assert!(f.open(&Backend::S3 { endpoint: "http://127.0.0.1:9".into(), bucket: "b".into(), region: "r".into() }).is_ok());
        assert!(f.open_url("s3://b?path_style=maybe").is_err());
    }

    #[test]
    fn azure_and_gcs_from_urls_with_referenced_credentials() {
        let mut server = mockito::Server::new();
        let az = server
            .mock("PUT", "/cont/t/obj")
            .match_header("authorization", mockito::Matcher::Regex("^SharedKey acct:".into()))
            .with_status(201)
            .create();
        let gs = server
            .mock("POST", "/upload/storage/v1/b/bkt/o")
            .match_query(mockito::Matcher::UrlEncoded("name".into(), "p/obj".into()))
            .match_header("authorization", "Bearer gtok")
            .with_status(200)
            .create();
        let f = StorageFactory::new().with_env(env_of(&[("AZURE_STORAGE_KEY", "a2V5"), ("GTOK", "gtok")]));
        let a = f.open_url(&format!("azblob://cont/t?account=acct&endpoint={}", server.url())).unwrap();
        a.put_object("obj", b"x").unwrap();
        let g = f.open_url(&format!("gs://bkt/p?endpoint={}&token_ref=env:GTOK", server.url())).unwrap();
        g.put_object("obj", b"y").unwrap();
        az.assert();
        gs.assert();
        // no key anywhere: refused by the reference's name
        let e = StorageFactory::new().with_env(env_of(&[])).open(&Backend::AzureBlob { account: "a".into(), container: "c".into() }).err().unwrap().to_string();
        assert!(e.contains("env:AZURE_STORAGE_KEY"), "{e}");
        assert!(f.supports(BackendKind::AzureBlob));
    }

    #[test]
    fn encryption_parameters_wrap_the_store() {
        let root = tmp("enc");
        let f = StorageFactory::new().with_env(env_of(&[("KEK", &"ab".repeat(32))]));
        let e = f.open_url(&format!("file://{}?encryption_key_ref=env:KEK", root.display())).unwrap();
        e.put_object("secret", b"clear words").unwrap();
        let raw = std::fs::read(root.join("secret")).unwrap();
        assert!(raw.starts_with(b"AOENC1"));
        assert_eq!(e.get_object("secret").unwrap().unwrap(), b"clear words");
        let mut server = mockito::Server::new();
        let m = server.mock("PUT", "/b/k").match_header("x-amz-server-side-encryption", "AES256").with_status(200).create();
        let f = f.with_env(env_of(&[("AWS_ACCESS_KEY_ID", "a"), ("AWS_SECRET_ACCESS_KEY", "s")]));
        f.open_url(&format!("s3://b?endpoint={}&sse=AES256", server.url())).unwrap().put_object("k", b"v").unwrap();
        m.assert();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn database_kinds_belong_to_their_drivers() {
        let f = StorageFactory::new();
        assert!(f.supports(BackendKind::S3));
        assert!(f.supports(BackendKind::Custom("s3".into())));
        assert!(!f.supports(BackendKind::Postgres));
        let e = f.open(&Backend::Postgres { url: "postgresql://x".into() }).err().unwrap().to_string();
        assert!(e.contains("postgres") && e.contains("driver"), "{e}");
    }

    #[test]
    fn open_config_takes_the_override_else_the_package_default() {
        let f = StorageFactory::new();
        let root = tmp("cfg");
        let local = PersistenceConfig { mode: PersistenceMode::Local, backend: None };
        let s = f.open_config(&local, PackageId::Pkgm, &root).unwrap();
        assert_eq!(s.root_path(), Some(root.as_path()));
        let mem = PersistenceConfig { mode: PersistenceMode::InMemory, backend: None };
        assert!(f.open_config(&mem, PackageId::Pkgm, &root).unwrap().root_path().is_none());
        let dist = PersistenceConfig { mode: PersistenceMode::Distributed, backend: None };
        let e = f.open_config(&dist, PackageId::Pkgm, &root).err().unwrap().to_string();
        assert!(e.contains("s3"), "{e}");
        let over = PersistenceConfig { mode: PersistenceMode::Distributed, backend: Some(Backend::InMemory) };
        assert!(f.open_config(&over, PackageId::Pkgm, &root).is_ok());
        assert!(f.open_config(&local, PackageId::Emit, &root).is_err(), "emit keeps no state");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn custom_params_name_everything() {
        let root = tmp("custom");
        let mut p = BTreeMap::new();
        p.insert("path".to_string(), root.display().to_string());
        p.insert("prefix".to_string(), "tenant-a".to_string());
        let s = StorageFactory::new().open(&Backend::Custom { kind_id: "file".into(), params: p }).unwrap();
        s.put_object("x", b"1").unwrap();
        assert!(root.join("tenant-a/x").is_file());
        assert!(StorageFactory::new().open(&Backend::Custom { kind_id: "tape".into(), params: BTreeMap::new() }).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(pct_decode("a%2Fb+c"), "a/b c");
        assert_eq!(pct_decode("100%"), "100%");
        assert_eq!(pct_decode("%zz"), "%zz");
    }
}
