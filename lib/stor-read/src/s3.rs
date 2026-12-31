//! S3-compatible object-store [`Storage`] backend.
//!
//! The object-store counterpart to [`crate::backend::PosixStorage`]:
//! objects are addressed by key (no path semantics — [`root_path`]
//! returns `None`), and each operation is one signed HTTP request to
//! an S3-compatible endpoint.
//!
//! Targets any S3-compatible endpoint: AWS S3
//! (`https://s3.<region>.amazonaws.com`), Pure FlashBlade, MinIO,
//! Wasabi, Ceph RGW, Huawei OceanStor Pacific, GCS-via-interop, etc.
//!
//! ## Auth
//!
//! AWS SigV4 from `fndn_prim::sigv4`, the fleet's one signer (no
//! `aws-sdk-s3` / `aws-sigv4` transitive stack), covering the four [`Storage`] verbs (PUT / GET / HEAD / DELETE) plus
//! `ListObjectsV2` for [`Storage::list_prefix`].
//!
//! ## Semantics vs POSIX
//!
//! - [`Storage::delete_object`] is **idempotent**: S3 `DeleteObject`
//!   returns success whether or not the key existed, so — unlike
//!   `PosixStorage` — deleting a missing key is `Ok(())`, not
//!   [`StorageError::NotFound`].
//! - [`Storage::flavor`] returns [`PosixFsFlavor::Generic`] — object
//!   stores have no POSIX filesystem flavor; `Generic` is the neutral
//!   synthetic identifier.
//! - Large objects: a body above the single-PUT bound goes in parts;
//!   [`Storage::put_object_stream`] sends a reader in parts of the
//!   profile's size (one or two parts in memory), and
//!   [`Storage::get_object_reader`] hands out the response body.

#![forbid(unsafe_code)]

use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use stor_ioc::PosixFsFlavor;

use crate::backend::{ObjectLock, ObjectVersion, Storage, StorageError, StorageStats, WormLock, WormMode};

/// files as objects: metadata, multipart from a file with resume, listings
pub mod object;

/// Config for an S3-compatible [`S3Storage`] backend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct S3Config {
    /// Endpoint URL. AWS: `https://s3.<region>.amazonaws.com`;
    /// vendor / MinIO: whatever the operator is given.
    pub endpoint: String,
    /// AWS region (used in the Sig v4 credential scope).
    pub region: String,
    pub access_key_id: String,
    /// Never serialized — kept out of any config dump / log.
    #[serde(skip_serializing)]
    pub secret_access_key: String,
    pub bucket: String,
    /// Path-style URLs (`/<bucket>/<key>`) vs virtual-host style.
    /// Path-style is required for most non-AWS S3 implementations and
    /// is the safe default.
    #[serde(default = "default_path_style")]
    pub path_style: bool,
    /// WHICH S3 THIS IS (user-ruled 2026-09-23: one walker, many profiles):
    /// the implementation behind the endpoint, by name — `rgw`, `minio`,
    /// `aws`, `storagegrid`, … — which decides how many keys a listing page
    /// asks for, how a 429 or a 5xx is met, and the pace where the endpoint
    /// publishes a ceiling. Empty or unknown = the conservative `generic`
    /// profile. Source and target are profiled SEPARATELY (a pack may read
    /// an RGW and write MinIO), which is why this sits on the store's own
    /// config rather than on the run.
    #[serde(default)]
    pub profile: String,
}

fn default_path_style() -> bool {
    true
}

/// S3-compatible object-store storage backend.
pub struct S3Storage {
    config: S3Config,
    client: Client,
    stats: Arc<Mutex<StorageStats>>,
    /// the endpoint's profile, resolved once at build time
    profile: base_stor::s3_profile::S3Profile,
    /// WHEN THE LAST REQUEST WENT OUT — the profile's request ceiling is
    /// kept on this side too (see `pace`)
    last_request: Mutex<Option<std::time::Instant>>,
    /// the largest body this backend sends as ONE PUT; above it the object
    /// is uploaded in parts (see `put_multipart`)
    single_put_max: u64,
    /// server-side encryption asked of the store on every object write
    sse: Option<ServerSideEncryption>,
}

/// SERVER-SIDE ENCRYPTION the store applies at rest (S3 `x-amz-server-side-encryption`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerSideEncryption {
    /// SSE-S3: keys the store manages (`AES256`).
    S3Managed,
    /// SSE-KMS: a key of the store's KMS (`aws:kms`); `None` = the bucket's default key.
    Kms { key_id: Option<String> },
}

impl ServerSideEncryption {
    /// `AES256` or `aws:kms[:<key id>]` (as a config value names it).
    pub fn parse(s: &str) -> Result<Self, StorageError> {
        match s.trim() {
            "AES256" | "aes256" | "s3" => Ok(Self::S3Managed),
            "aws:kms" | "kms" => Ok(Self::Kms { key_id: None }),
            other => match other.strip_prefix("aws:kms:").or_else(|| other.strip_prefix("kms:")) {
                Some(k) if !k.is_empty() => Ok(Self::Kms { key_id: Some(k.to_string()) }),
                _ => Err(StorageError::Backend(format!("server-side encryption {other:?}: AES256, aws:kms or aws:kms:<key id>"))),
            },
        }
    }

    fn headers(&self) -> Vec<(&'static str, String)> {
        match self {
            Self::S3Managed => vec![("x-amz-server-side-encryption", "AES256".into())],
            Self::Kms { key_id } => {
                let mut h = vec![("x-amz-server-side-encryption", "aws:kms".to_string())];
                if let Some(k) = key_id {
                    h.push(("x-amz-server-side-encryption-aws-kms-key-id", k.clone()));
                }
                h
            }
        }
    }
}

/// THE SINGLE-PUT CEILING S3 ITSELF SETS: five gibibytes. A container above
/// it cannot be written with one request by any implementation, so the
/// publish uploads it in parts.
pub const SINGLE_PUT_MAX: u64 = 5 * 1024 * 1024 * 1024;

static BEFORE_SENDING: std::sync::OnceLock<fn(u64)> = std::sync::OnceLock::new();

/// Call `wait` with the size of every body before it is sent: a process that
/// keeps a transfer pace waits there.
pub fn before_sending(wait: fn(u64)) {
    let _ = BEFORE_SENDING.set(wait);
}

impl S3Storage {
    /// Build a backend with a fresh blocking HTTP client. Validates
    /// that the endpoint parses and uses http/https.
    pub fn new(config: S3Config) -> Result<Self, StorageError> {
        let parsed = url::Url::parse(&config.endpoint)
            .map_err(|e| StorageError::Backend(format!("endpoint invalid: {e}")))?;
        if parsed.scheme() != "https" && parsed.scheme() != "http" {
            return Err(StorageError::Backend(format!(
                "endpoint must use https or http (got {})",
                parsed.scheme()
            )));
        }
        Ok(Self::with_client(config, crate::web::client()?))
    }

    /// Build a backend with an injected client — lets tests point at a
    /// mock server without HTTPS validation.
    pub fn with_client(config: S3Config, client: Client) -> Self {
        let profile = base_stor::s3_profile::S3Profile::named(&config.profile);
        Self {
            config,
            client,
            stats: Arc::new(Mutex::new(StorageStats::default())),
            profile,
            last_request: Mutex::new(None),
            single_put_max: SINGLE_PUT_MAX,
            sse: None,
        }
    }

    /// Lower the single-PUT ceiling — for a gateway that refuses large
    /// bodies, and for the tests, which cannot move five gibibytes.
    pub fn with_single_put_max(mut self, bytes: u64) -> Self {
        self.single_put_max = bytes.max(1);
        self
    }

    /// Use an already-resolved profile instead of the one the config's name
    /// selects — for a caller that holds one (a flag the card passed), and
    /// for the tests, which cut parts of a few bytes.
    pub fn with_profile(mut self, profile: base_stor::s3_profile::S3Profile) -> Self {
        self.profile = profile;
        self
    }

    /// Ask the store to encrypt every object it writes (SSE-S3 or SSE-KMS):
    /// the header rides on single PUTs, copies and the creation of a
    /// multipart upload, never on its parts.
    pub fn with_server_side_encryption(mut self, sse: ServerSideEncryption) -> Self {
        self.sse = Some(sse);
        self
    }

    /// The profile this store reads and writes under.
    pub fn profile(&self) -> &base_stor::s3_profile::S3Profile {
        &self.profile
    }

    fn bump_stats(&self, f: impl FnOnce(&mut StorageStats)) {
        if let Ok(mut s) = self.stats.lock() {
            f(&mut s);
        }
    }

    /// Reject keys that can't be safe object keys. Mirrors
    /// `PosixStorage`'s key discipline for cross-backend consistency.
    fn check_key(key: &str) -> Result<(), StorageError> {
        if key.is_empty() {
            return Err(StorageError::InvalidKey("empty key".into()));
        }
        // a `..` SEGMENT climbs; `notes..txt` is a file name like any other
        if key.split('/').any(|c| c == "..") {
            return Err(StorageError::InvalidKey(format!("contains ..: {key}")));
        }
        if key.starts_with('/') {
            return Err(StorageError::InvalidKey(format!("absolute key: {key}")));
        }
        Ok(())
    }

    fn host(&self) -> Result<String, StorageError> {
        let parsed = url::Url::parse(&self.config.endpoint)
            .map_err(|e| StorageError::Backend(format!("endpoint invalid: {e}")))?;
        let mut host = parsed
            .host_str()
            .ok_or_else(|| StorageError::Backend("endpoint has no host".into()))?
            .to_string();
        if let Some(port) = parsed.port() {
            let scheme_default = matches!((parsed.scheme(), port), ("http", 80) | ("https", 443));
            if !scheme_default {
                host.push(':');
                host.push_str(&port.to_string());
            }
        }
        Ok(host)
    }

    /// Canonical request path for an object key.
    fn object_path(&self, key: &str) -> String {
        if self.config.path_style {
            format!("/{}/{}", self.config.bucket, uri_encode(key, false))
        } else {
            format!("/{}", uri_encode(key, false))
        }
    }

    /// Canonical request path for bucket-level operations (list).
    fn bucket_path(&self) -> String {
        if self.config.path_style {
            format!("/{}", self.config.bucket)
        } else {
            "/".to_string()
        }
    }

    /// Sign + send one request with no body (GET/HEAD/DELETE).
    /// Returns the response. `query` is the already-encoded canonical
    /// query string (`""` for none).
    fn send_empty(
        &self,
        method: &str,
        path: &str,
        query: &str,
    ) -> Result<reqwest::blocking::Response, StorageError> {
        let payload_hash = hex::encode(Sha256::digest([]));
        self.send(method, path, query, &payload_hash, Vec::new(), &[])
    }

    /// THE PROFILE'S REQUEST CEILING, KEPT ON THIS SIDE TOO (the scope's P4:
    /// "the published request ceiling paced on the write side"). The walker
    /// paces what it READS; a publish is a burst of PUTs against the same
    /// gateway and was paced by nothing. Requests are held at least
    /// `1/rate_limit_rps` apart; a profile without a ceiling waits never.
    fn pace(&self) {
        let Some(rps) = self.profile.rate_limit_rps.filter(|r| *r > 0) else {
            return;
        };
        let gap = std::time::Duration::from_secs_f64(1.0 / f64::from(rps));
        let mut last = match self.last_request.lock() {
            Ok(l) => l,
            Err(e) => e.into_inner(),
        };
        if let Some(t) = *last {
            let since = t.elapsed();
            if since < gap {
                std::thread::sleep(gap - since);
            }
        }
        *last = Some(std::time::Instant::now());
    }

    /// [`Self::send_counted`] without the count.
    fn send(
        &self,
        method: &str,
        path: &str,
        query: &str,
        payload_hash: &str,
        body: Vec<u8>,
        extra: &[(&str, String)],
    ) -> Result<reqwest::blocking::Response, StorageError> {
        self.send_counted(method, path, query, payload_hash, body, extra).map(|(r, _)| r)
    }

    /// Sign + send, PACED AND RETRIED under the profile (the scope's P4). A
    /// transport error and a 429/5xx are met the way the walker meets them:
    /// `retry_tries` attempts with an exponential backoff from
    /// `retry_backoff_ms`. Every method this backend uses is idempotent —
    /// a PUT of the same key with the same body, a DELETE, a read — so a
    /// retried request cannot write something twice; the completion of an
    /// upload answers a repeat with 404 ([`Self::complete`] judges it by the
    /// number of attempts, the second value).
    fn send_counted(
        &self,
        method: &str,
        path: &str,
        query: &str,
        payload_hash: &str,
        body: Vec<u8>,
        extra: &[(&str, String)],
    ) -> Result<(reqwest::blocking::Response, u32), StorageError> {
        if let Some(wait) = BEFORE_SENDING.get().filter(|_| !body.is_empty()) {
            wait(body.len() as u64);
        }
        // SSE on an object write: a PUT that is no part, the creation of an upload
        let writes_object = (method == "PUT" && !query.contains("partNumber=")) || (method == "POST" && query.starts_with("uploads"));
        let with_sse: Vec<(&str, String)>;
        let extra = match self.sse.as_ref().filter(|_| writes_object) {
            Some(sse) => {
                let mut v: Vec<(&str, String)> = extra.to_vec();
                for (k, val) in sse.headers() {
                    v.push((k, val));
                }
                with_sse = v;
                &with_sse[..]
            }
            None => extra,
        };
        let tries = self.profile.retry_tries.max(1);
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            self.pace();
            let last = attempt >= tries;
            match self.send_once(method, path, query, payload_hash, body.clone(), extra) {
                Ok(resp) if last || !worth_retrying(resp.status().as_u16()) => return Ok((resp, attempt)),
                Ok(_) => {}
                Err(e) if last => return Err(e),
                Err(_) => {}
            }
            let backoff = self
                .profile
                .retry_backoff_ms
                .saturating_mul(1u64 << (attempt - 1).min(6));
            std::thread::sleep(std::time::Duration::from_millis(backoff));
        }
    }

    /// One signed attempt.
    fn send_once(
        &self,
        method: &str,
        path: &str,
        query: &str,
        payload_hash: &str,
        body: Vec<u8>,
        extra: &[(&str, String)],
    ) -> Result<reqwest::blocking::Response, StorageError> {
        let now = Utc::now();
        let host = self.host()?;
        let mut headers: Vec<(String, String)> = vec![
            ("host".into(), host),
            ("x-amz-content-sha256".into(), payload_hash.to_string()),
            ("x-amz-date".into(), now.format("%Y%m%dT%H%M%SZ").to_string()),
        ];
        for (k, v) in extra {
            headers.push((k.to_string(), v.clone()));
        }
        if method == "PUT" || method == "POST" {
            headers.push(("content-length".into(), body.len().to_string()));
        }
        let auth = sign_v4(
            method,
            path,
            query,
            &headers,
            payload_hash,
            &self.config.access_key_id,
            &self.config.secret_access_key,
            &self.config.region,
            "s3",
            now,
        );
        headers.push(("authorization".into(), auth));

        let url = build_url(&self.config.endpoint, path, query);
        let limit = crate::web::limit(body.len());
        let mut req = match method {
            "GET" => self.client.get(&url),
            "HEAD" => self.client.head(&url),
            "PUT" => self.client.put(&url).body(body),
            // the multipart upload's create and complete (see `put_multipart`)
            "POST" => self.client.post(&url).body(body),
            "DELETE" => self.client.delete(&url),
            other => return Err(StorageError::Backend(format!("unsupported method {other}"))),
        };
        for (k, v) in &headers {
            // reqwest sets host + content-length itself.
            if k != "host" && k != "content-length" {
                req = req.header(k.as_str(), v.as_str());
            }
        }
        req.timeout(limit)
            .send()
            .map_err(|e| StorageError::Backend(format!("{method} {url}: {e}")))
    }

    /// Shared PUT-object logic with optional extra (object-lock) headers.
    fn put_inner(
        &self,
        key: &str,
        data: &[u8],
        extra: &[(&str, String)],
    ) -> Result<StorageStats, StorageError> {
        Self::check_key(key)?;
        // A CONTAINER ABOVE THE SINGLE-PUT BOUND GOES IN PARTS (the scope's
        // P4): no implementation takes more than five gibibytes in one PUT,
        // and the parts are cut to the PROFILE's floor.
        if data.len() as u64 > self.single_put_max {
            return self.put_multipart(key, data, extra);
        }
        let payload_hash = hex::encode(Sha256::digest(data));
        let path = self.object_path(key);
        let resp = self.send("PUT", &path, "", &payload_hash, data.to_vec(), extra)?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(http_error(status, resp));
        }
        let n = data.len() as u64;
        self.bump_stats(|s| {
            s.bytes_written += n;
            s.objects_written += 1;
        });
        Ok(StorageStats {
            bytes_written: n,
            objects_written: 1,
            ..Default::default()
        })
    }

    /// THE PART SIZE IS THE PROFILE'S FLOOR, RAISED WHERE THE OBJECT NEEDS IT
    /// (the scope's P4: "the profile's multipart floor honoured on the
    /// publish"). A part under the endpoint's floor is refused mid-upload —
    /// with every part before it already sent — so the floor is the smallest
    /// part this may cut, and an object too big to fit in `max_parts` of them
    /// raises the part size instead of failing late.
    fn part_size(&self, len: u64) -> u64 {
        let floor = self.profile.multipart_floor.max(1);
        let parts = u64::from(self.profile.max_parts.max(1));
        floor.max(len.div_ceil(parts))
    }

    /// COMPLETE AN UPLOAD of `parts` (number, ETag), `size` bytes together.
    /// The answer of a completion can be lost: the repeat is told that there
    /// is no such upload, though the object is there. Then the object itself
    /// is asked ([`Self::is_the_upload`]).
    fn complete(&self, key: &str, path: &str, upload: &str, parts: &[(u32, String)], size: u64) -> Result<(), StorageError> {
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (n, etag) in parts {
            xml.push_str(&format!("<Part><PartNumber>{n}</PartNumber><ETag>{}</ETag></Part>", etag.replace('&', "&amp;").replace('<', "&lt;")));
        }
        xml.push_str("</CompleteMultipartUpload>");
        let q = canonical_query_string(&[("uploadId".into(), upload.to_string())]);
        let hash = hex::encode(Sha256::digest(xml.as_bytes()));
        let (resp, tries) = match self.send_counted("POST", path, &q, &hash, xml.into_bytes(), &[]) {
            Ok(r) => r,
            Err(e) => return if self.is_the_upload(key, parts, size, false).unwrap_or(false) { Ok(()) } else { Err(e) },
        };
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            let e = http_error(status, resp);
            return if status == 404 && self.is_the_upload(key, parts, size, tries > 1).unwrap_or(false) { Ok(()) } else { Err(e) };
        }
        // A COMPLETE THAT FAILED WITH A 200 (S3 answers the completion with a
        // 200 whose BODY carries the error): the object is not there, and a
        // reader must not be told it is.
        let done = resp.text().map_err(|e| StorageError::Backend(format!("complete multipart {key}: {e}")))?;
        if done.contains("<Error>") {
            let code = extract_tag(&done, "Code").unwrap_or_else(|| "Error".into());
            return Err(StorageError::Backend(format!("complete multipart {key}: {code}")));
        }
        Ok(())
    }

    /// Is the object at `key` the one these parts make? Its size and its ETag:
    /// the MD5 of the parts' MD5s and their number. Where the store's ETags
    /// are no MD5 (server-side encryption) only the number can be compared:
    /// enough when an earlier `repeated` completion can have made it, else an
    /// older object of the same size would pass for the new one.
    fn is_the_upload(&self, key: &str, parts: &[(u32, String)], size: u64, repeated: bool) -> Result<bool, StorageError> {
        let Some(h) = self.head_meta(key)? else { return Ok(false) };
        let etag = h.etag.trim_matches('"').to_ascii_lowercase();
        if h.size != size {
            return Ok(false);
        }
        let mut md5s = Vec::with_capacity(parts.len() * 16);
        for (_, t) in parts {
            md5s.extend(hex::decode(t.trim_matches('"')).unwrap_or_default());
        }
        let count = format!("-{}", parts.len());
        let made = format!("{}{count}", hex::encode(<md5::Md5 as md5::Digest>::digest(&md5s)));
        Ok(etag == made || (repeated && etag.ends_with(&count)))
    }

    /// Upload one object in parts: create, send each part, complete. A failure
    /// anywhere aborts the upload, so a gateway is never left holding the
    /// parts of an object that will never exist.
    fn put_multipart(
        &self,
        key: &str,
        data: &[u8],
        extra: &[(&str, String)],
    ) -> Result<StorageStats, StorageError> {
        let size = self.part_size(data.len() as u64) as usize;
        self.put_multipart_from(key, &mut &data[..], size, Vec::new(), extra)
    }

    /// [`Self::put_multipart`] OVER A READER: parts of `size` bytes read one
    /// at a time (`first` = bytes already read from it), so an object of any
    /// length moves with one part in memory.
    fn put_multipart_from(
        &self,
        key: &str,
        reader: &mut dyn std::io::Read,
        size: usize,
        first: Vec<u8>,
        extra: &[(&str, String)],
    ) -> Result<StorageStats, StorageError> {
        let path = self.object_path(key);
        let empty_hash = hex::encode(Sha256::digest([]));
        let create_q = canonical_query_string(&[("uploads".into(), String::new())]);
        let resp = self.send("POST", &path, &create_q, &empty_hash, Vec::new(), extra)?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(http_error(status, resp));
        }
        let body = resp
            .text()
            .map_err(|e| StorageError::Backend(format!("create multipart {key}: {e}")))?;
        let upload_id = extract_tag(&body, "UploadId")
            .map(|v| xml_unescape(&v))
            .ok_or_else(|| {
                StorageError::Backend(format!("create multipart {key}: no UploadId in the answer"))
            })?;

        let mut total = 0u64;
        let run = || -> Result<Vec<(u32, String)>, StorageError> {
            let mut tags = Vec::new();
            let mut pending = first;
            for i in 0usize.. {
                let need = size.saturating_sub(pending.len());
                let mut more = read_full(reader, need).map_err(|e| StorageError::Backend(format!("read {key}: {e}")))?;
                pending.append(&mut more);
                if pending.is_empty() && i > 0 {
                    break;
                }
                let chunk = std::mem::take(&mut pending);
                let last = chunk.len() < size;
                total += chunk.len() as u64;
                let chunk = &chunk[..];
                let n = u32::try_from(i + 1).map_err(|_| {
                    StorageError::Backend(format!("{key}: more parts than a part number holds"))
                })?;
                let q = canonical_query_string(&[
                    ("partNumber".into(), n.to_string()),
                    ("uploadId".into(), upload_id.clone()),
                ]);
                let hash = hex::encode(Sha256::digest(chunk));
                let resp = self.send("PUT", &path, &q, &hash, chunk.to_vec(), &[])?;
                let st = resp.status().as_u16();
                if !(200..300).contains(&st) {
                    return Err(http_error(st, resp));
                }
                let etag = resp
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_string();
                tags.push((n, etag));
                if last {
                    break;
                }
            }
            Ok(tags)
        };

        let tags = match run() {
            Ok(t) => t,
            Err(e) => {
                // best effort: the upload must not outlive the attempt
                let q = canonical_query_string(&[("uploadId".into(), upload_id.clone())]);
                let _ = self.send("DELETE", &path, &q, &empty_hash, Vec::new(), &[]);
                return Err(e);
            }
        };

        if let Err(e) = self.complete(key, &path, &upload_id, &tags, total) {
            // its parts cost space until someone removes them
            let q = canonical_query_string(&[("uploadId".into(), upload_id.clone())]);
            let _ = self.send("DELETE", &path, &q, &empty_hash, Vec::new(), &[]);
            return Err(e);
        }
        let n = total;
        self.bump_stats(|s| {
            s.bytes_written += n;
            s.objects_written += 1;
        });
        Ok(StorageStats {
            bytes_written: n,
            objects_written: 1,
            ..Default::default()
        })
    }
}

impl S3Storage {
    /// One listed object: key, size, and its last-modified time as a
    /// Unix timestamp (0 when the listing carries none) — what a crawl of
    /// an object store is made of (the pack card's `s3://` source).
    pub fn list_objects(&self, prefix: &str) -> Result<Vec<ObjectInfo>, StorageError> {
        let mut out = Vec::new();
        let mut continuation: Option<String> = None;
        let path = self.bucket_path();
        for _ in 0..100_000 {
            let mut params: Vec<(String, String)> = vec![
                ("list-type".into(), "2".into()),
                // THE PAGE IS THE PROFILE'S (user-ruled 2026-09-23)
                ("max-keys".into(), self.profile.max_keys.to_string()),
                ("prefix".into(), prefix.to_string()),
            ];
            if let Some(token) = &continuation {
                params.push(("continuation-token".into(), token.clone()));
            }
            let query = canonical_query_string(&params);
            let resp = self.send_empty("GET", &path, &query)?;
            let status = resp.status().as_u16();
            if !(200..300).contains(&status) {
                return Err(http_error(status, resp));
            }
            let body = resp
                .text()
                .map_err(|e| StorageError::Backend(format!("read list body: {e}")))?;
            out.extend(extract_objects(&body));
            self.bump_stats(|s| s.objects_read += 1);
            continuation = next_page(prefix, &body, continuation.as_deref())?;
            if continuation.is_none() {
                return Ok(out);
            }
        }
        Err(StorageError::Backend(format!("the list of {prefix} does not end")))
    }

}

impl Storage for S3Storage {
    fn root_path(&self) -> Option<&Path> {
        None
    }

    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError> {
        self.put_inner(key, data, &[])
    }

    /// Streamed: the first part decides — an object that fits in one part
    /// goes in one PUT, a longer one in parts read one at a time (an unknown
    /// length is cut in parts of [`STREAM_PART_MIN`] or the profile's floor).
    fn put_object_stream(
        &self,
        key: &str,
        reader: &mut dyn std::io::Read,
        size: Option<u64>,
    ) -> Result<StorageStats, StorageError> {
        Self::check_key(key)?;
        let part = match size {
            Some(n) => self.part_size(n),
            None => self.part_size(0).max(STREAM_PART_MIN),
        } as usize;
        let io = |e: std::io::Error| StorageError::Backend(format!("read {key}: {e}"));
        let mut first = read_full(reader, part).map_err(io)?;
        if first.len() < part {
            return self.put_inner(key, &first, &[]);
        }
        let mut second = read_full(reader, part).map_err(io)?;
        if second.is_empty() {
            return self.put_inner(key, &first, &[]);
        }
        // two parts read: the upload starts with both, the rest follows
        first.append(&mut second);
        let (a, b) = first.split_at(part);
        let (a, b) = (a.to_vec(), b.to_vec());
        let mut rest = std::io::Read::chain(std::io::Cursor::new(b), reader);
        self.put_multipart_from(key, &mut rest, part, a, &[])
    }

    /// Streamed: the response body, read as the caller reads.
    fn get_object_reader(&self, key: &str) -> Result<Option<Box<dyn std::io::Read + Send>>, StorageError> {
        Self::check_key(key)?;
        let resp = self.send_empty("GET", &self.object_path(key), "")?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(http_error(status, resp));
        }
        self.bump_stats(|s| s.objects_read += 1);
        Ok(Some(Box::new(crate::backend::CountingReader { inner: resp, stats: self.stats.clone() })))
    }

    fn put_object_worm(
        &self,
        key: &str,
        data: &[u8],
        lock: &WormLock,
    ) -> Result<StorageStats, StorageError> {
        // Apply the object lock at write time via the standard S3 Object Lock
        // headers (the bucket must have Object Lock enabled).
        let mut extra = vec![
            ("x-amz-object-lock-mode", lock.mode.as_s3().to_string()),
            (
                "x-amz-object-lock-retain-until-date",
                lock.retain_until.clone(),
            ),
        ];
        // S3 takes an object lock only with a checksum of the body (the
        // signed payload hash does not count); an upload in parts has none
        // for the whole
        if data.len() as u64 <= self.single_put_max {
            use base64::Engine as _;
            extra.push((
                "x-amz-checksum-sha256",
                base64::engine::general_purpose::STANDARD.encode(Sha256::digest(data)),
            ));
        }
        self.put_inner(key, data, &extra)
    }

    fn has_object_lock(&self) -> Result<bool, StorageError> {
        // GetObjectLockConfiguration. A bucket without one (404)
        // and a store that does not know the call (405, 501) lock nothing;
        // any other answer says nothing and is an error
        let resp = self.send_empty("GET", &self.bucket_path(), "object-lock=")?;
        let status = resp.status().as_u16();
        match status {
            200..=299 => {
                let body = resp.text().map_err(|e| StorageError::Backend(format!("read the object lock configuration: {e}")))?;
                Ok(extract_tag(&body, "ObjectLockEnabled").is_some_and(|v| v.trim().eq_ignore_ascii_case("enabled")))
            }
            404 => {
                let body = resp.text().unwrap_or_default();
                if body.contains("NoSuchBucket") {
                    return Err(StorageError::Backend(format!("HTTP 404: no bucket {}", self.config.bucket)));
                }
                Ok(false)
            }
            405 | 501 => Ok(false),
            _ => Err(http_error(status, resp)),
        }
    }

    fn object_lock(&self, key: &str) -> Result<ObjectLock, StorageError> {
        Self::check_key(key)?;
        let path = self.object_path(key);
        // GetObjectRetention and GetObjectLegalHold, never the HEAD headers:
        // a store leaves those out for a caller without the right to see
        // them, which would read as "not locked"
        let one = |query: &str| -> Result<Option<String>, StorageError> {
            let resp = self.send_empty("GET", &path, query)?;
            let status = resp.status().as_u16();
            match status {
                200..=299 => resp.text().map(Some).map_err(|e| StorageError::Backend(format!("read ?{query} of {key}: {e}"))),
                400 | 404 => {
                    let body = resp.text().unwrap_or_default();
                    // an object without a retention; a bucket without the lock
                    if body.contains("NoSuchObjectLockConfiguration") || body.contains("ObjectLockConfigurationNotFound") || (status == 400 && body.contains("InvalidRequest")) {
                        return Ok(None);
                    }
                    let said: String = body.chars().take(512).collect();
                    Err(StorageError::Backend(format!("HTTP {status} for ?{query} of {key}: {said}")))
                }
                405 | 501 => Ok(None),
                _ => Err(http_error(status, resp)),
            }
        };
        let mut lock = ObjectLock::default();
        if let Some(body) = one("retention=")? {
            let mode = extract_tag(&body, "Mode").unwrap_or_default();
            lock.mode = match mode.trim() {
                "COMPLIANCE" => Some(WormMode::Compliance),
                "GOVERNANCE" => Some(WormMode::Governance),
                _ => None,
            };
            if let Some(t) = extract_tag(&body, "RetainUntilDate") {
                let t = fndn_prim::time::parse_rfc3339_or_utc(t.trim()).map_err(|_| StorageError::Backend(format!("{key}: RetainUntilDate {t:?} is no time")))?;
                lock.retain_until = Some(t);
            }
        }
        if let Some(body) = one("legal-hold=")? {
            lock.legal_hold = extract_tag(&body, "Status").is_some_and(|v| v.trim() == "ON");
        }
        Ok(lock)
    }

    fn list_versions(&self, prefix: &str) -> Result<Vec<ObjectVersion>, StorageError> {
        let path = self.bucket_path();
        let mut out = Vec::new();
        let (mut key_marker, mut version_marker) = (String::new(), String::new());
        for _ in 0..100_000 {
            let mut params: Vec<(String, String)> =
                vec![("versions".into(), String::new()), ("max-keys".into(), self.profile.max_keys.to_string()), ("prefix".into(), prefix.to_string())];
            if !key_marker.is_empty() {
                params.push(("key-marker".into(), key_marker.clone()));
            }
            if !version_marker.is_empty() {
                params.push(("version-id-marker".into(), version_marker.clone()));
            }
            let resp = self.send_empty("GET", &path, &canonical_query_string(&params))?;
            let status = resp.status().as_u16();
            if !(200..300).contains(&status) {
                return Err(http_error(status, resp));
            }
            let body = resp.text().map_err(|e| StorageError::Backend(format!("read the versions: {e}")))?;
            out.extend(extract_versions(&body));
            if !is_truncated(&body) {
                return Ok(out);
            }
            let next = extract_tag(&body, "NextKeyMarker").map(|v| xml_unescape(&v)).unwrap_or_default();
            let next_version = extract_tag(&body, "NextVersionIdMarker").unwrap_or_default();
            if next.is_empty() || (next == key_marker && next_version == version_marker) {
                return Err(StorageError::Backend(format!("the version list of {prefix} does not end")));
            }
            (key_marker, version_marker) = (next, next_version);
        }
        Err(StorageError::Backend(format!("the version list of {prefix} does not end")))
    }

    fn delete_version(&self, key: &str, version: &str) -> Result<(), StorageError> {
        Self::check_key(key)?;
        let query = canonical_query_string(&[("versionId".into(), version.to_string())]);
        let resp = self.send_empty("DELETE", &self.object_path(key), &query)?;
        let status = resp.status().as_u16();
        if (200..300).contains(&status) || status == 404 {
            return Ok(());
        }
        Err(http_error(status, resp))
    }

    fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        Self::check_key(key)?;
        let path = self.object_path(key);
        let resp = self.send_empty("GET", &path, "")?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(http_error(status, resp));
        }
        let bytes = crate::web::read_body(resp).map_err(|e| StorageError::Backend(format!("read body for {key}: {e}")))?;
        let n = bytes.len() as u64;
        self.bump_stats(|s| {
            s.bytes_read += n;
            s.objects_read += 1;
        });
        Ok(Some(bytes))
    }

    fn get_object_range(
        &self,
        key: &str,
        offset: u64,
        len: u64,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        Self::check_key(key)?;
        if len == 0 {
            return Ok(Some(Vec::new()));
        }
        let path = self.object_path(key);
        let payload_hash = hex::encode(Sha256::digest([]));
        // HTTP `Range` is inclusive; signed as an extra header (sign_v4 sorts).
        let end = offset.saturating_add(len - 1);
        let range = format!("bytes={offset}-{end}");
        let resp = self.send("GET", &path, "", &payload_hash, Vec::new(), &[("range", range)])?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Ok(None);
        }
        // 416 Range Not Satisfiable = the offset is at/past the object end.
        if status == 416 {
            return Ok(Some(Vec::new()));
        }
        if !(200..300).contains(&status) {
            return Err(http_error(status, resp));
        }
        let bytes = crate::web::read_body(resp).map_err(|e| StorageError::Backend(format!("read range body for {key}: {e}")))?;
        let n = bytes.len() as u64;
        self.bump_stats(|s| {
            s.bytes_read += n;
            s.objects_read += 1;
        });
        Ok(Some(bytes))
    }

    fn head_object(&self, key: &str) -> Result<bool, StorageError> {
        Self::check_key(key)?;
        let path = self.object_path(key);
        let resp = self.send_empty("HEAD", &path, "")?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Ok(false);
        }
        if !(200..300).contains(&status) {
            return Err(http_error(status, resp));
        }
        Ok(true)
    }

    fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        Self::check_key(key)?;
        let path = self.object_path(key);
        let resp = self.send_empty("DELETE", &path, "")?;
        let status = resp.status().as_u16();
        // S3 DeleteObject is idempotent — 204 whether or not the key
        // existed. 404 (some gateways) is also treated as success.
        if (200..300).contains(&status) || status == 404 {
            return Ok(());
        }
        Err(http_error(status, resp))
    }

    fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let mut out = Vec::new();
        let mut continuation: Option<String> = None;
        let path = self.bucket_path();
        // Bound the paging loop defensively against a misbehaving
        // endpoint that always reports truncation.
        for _ in 0..100_000 {
            let mut params: Vec<(String, String)> = vec![
                ("list-type".into(), "2".into()),
                // THE PAGE IS THE PROFILE'S (user-ruled 2026-09-23)
                ("max-keys".into(), self.profile.max_keys.to_string()),
                ("prefix".into(), prefix.to_string()),
            ];
            if let Some(token) = &continuation {
                params.push(("continuation-token".into(), token.clone()));
            }
            let query = canonical_query_string(&params);
            let resp = self.send_empty("GET", &path, &query)?;
            let status = resp.status().as_u16();
            if !(200..300).contains(&status) {
                return Err(http_error(status, resp));
            }
            let body = resp
                .text()
                .map_err(|e| StorageError::Backend(format!("read list body: {e}")))?;
            for key in extract_keys(&body) {
                out.push(key);
            }
            self.bump_stats(|s| s.objects_read += 1);
            continuation = next_page(prefix, &body, continuation.as_deref())?;
            if continuation.is_none() {
                return Ok(out);
            }
        }
        Err(StorageError::Backend(format!("the list of {prefix} does not end")))
    }

    fn flavor(&self) -> PosixFsFlavor {
        PosixFsFlavor::Generic
    }

    fn stats(&self) -> StorageStats {
        self.stats.lock().map(|s| *s).unwrap_or_default()
    }
}

// ─── HTTP error mapping ──────────────────────────────────────────

/// The smallest part a stream of unknown length is cut into (8 MiB): with
/// 10 000 parts an S3 multipart takes 80 GB at this size.
pub const STREAM_PART_MIN: u64 = 8 << 20;

/// Read up to `n` bytes (fewer only at the end of the reader).
pub(crate) fn read_full(r: &mut dyn std::io::Read, n: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(n);
    std::io::Read::read_to_end(&mut std::io::Read::take(r, n as u64), &mut buf)?;
    Ok(buf)
}

pub(crate) fn http_error(status: u16, resp: reqwest::blocking::Response) -> StorageError {
    let body = resp.text().unwrap_or_default();
    let snippet: String = body.chars().take(512).collect();
    match status {
        401 | 403 => StorageError::Backend(format!("auth rejected (HTTP {status}): {snippet}")),
        _ => StorageError::Backend(format!("HTTP {status}: {snippet}")),
    }
}

// ─── ListObjectsV2 XML scanning ──────────────────────────────────
//
// Minimal hand-scanning rather than a full XML parser: `<Key>` appears
// only inside `<Contents>` in a ListBucketResult (common prefixes use
// `<Prefix>`), so collecting every `<Key>…</Key>` is correct.

/// A listed object (see [`S3Storage::list_objects`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectInfo {
    pub key: String,
    pub size: u64,
    /// last-modified as Unix seconds (0 = unknown)
    pub mtime: i64,
}

/// Every `<Contents>` block of a ListObjectsV2 body: key, size and
/// last-modified (RFC 3339 `2026-09-08T03:13:43.000Z` → Unix seconds).
fn extract_objects(body: &str) -> Vec<ObjectInfo> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("<Contents>") {
        let after = &rest[start + "<Contents>".len()..];
        let Some(end) = after.find("</Contents>") else { break };
        let block = &after[..end];
        if let Some(key) = extract_tag(block, "Key") {
            let size = extract_tag(block, "Size").and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
            let mtime = extract_tag(block, "LastModified").map(|v| rfc3339_to_unix(v.trim())).unwrap_or(0);
            out.push(ObjectInfo { key: xml_unescape(&key), size, mtime });
        }
        rest = &after[end + "</Contents>".len()..];
    }
    out
}

/// Every `<Version>` and `<DeleteMarker>` block of a ListObjectVersions body.
fn extract_versions(body: &str) -> Vec<ObjectVersion> {
    let mut out = Vec::new();
    for (open, close, delete_marker) in [("<Version>", "</Version>", false), ("<DeleteMarker>", "</DeleteMarker>", true)] {
        let mut rest = body;
        while let Some(start) = rest.find(open) {
            let after = &rest[start + open.len()..];
            let Some(end) = after.find(close) else { break };
            let block = &after[..end];
            if let Some(key) = extract_tag(block, "Key") {
                out.push(ObjectVersion {
                    key: xml_unescape(&key),
                    version: extract_tag(block, "VersionId").unwrap_or_default(),
                    latest: extract_tag(block, "IsLatest").is_some_and(|v| v.trim() == "true"),
                    delete_marker,
                });
            }
            rest = &after[end + close.len()..];
        }
    }
    out
}

/// `YYYY-MM-DDTHH:MM:SS[.fff]Z` → Unix seconds; 0 when it does not parse.
fn rfc3339_to_unix(s: &str) -> i64 {
    fndn_prim::time::parse_rfc3339_or_utc(s).unwrap_or(0)
}

/// WHAT IS WORTH ANOTHER ATTEMPT: the gateway saying "too many" (429) or
/// "not now" (500, 502, 503, 504). Everything else — a 403, a 404, a
/// malformed request — is an answer, and repeating it only costs time.
pub(crate) fn worth_retrying(status: u16) -> bool {
    matches!(status, 429 | 500 | 502 | 503 | 504)
}

fn extract_keys(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("<Key>") {
        let after = &rest[start + "<Key>".len()..];
        if let Some(end) = after.find("</Key>") {
            out.push(xml_unescape(&after[..end]));
            rest = &after[end + "</Key>".len()..];
        } else {
            break;
        }
    }
    out
}

fn is_truncated(body: &str) -> bool {
    extract_tag(body, "IsTruncated")
        .map(|v| v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// The token of the page after `body`; `None` = this was the last. A page that
/// says more follows and does not say where is an error: the part that was
/// read is not the whole.
fn next_page(prefix: &str, body: &str, current: Option<&str>) -> Result<Option<String>, StorageError> {
    if !is_truncated(body) {
        return Ok(None);
    }
    match next_continuation_token(body) {
        Some(t) if !t.is_empty() && Some(t.as_str()) != current => Ok(Some(t)),
        _ => Err(StorageError::Backend(format!("the list of {prefix} is cut off: the store says more follows and not where"))),
    }
}

fn next_continuation_token(body: &str) -> Option<String> {
    extract_tag(body, "NextContinuationToken").map(|v| xml_unescape(&v))
}

pub(crate) fn extract_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

pub(crate) fn xml_unescape(s: &str) -> String {
    // `&amp;` LAST: a key holding the text `&lt;` is listed as `&amp;lt;`
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

// ─── URL + AWS Sig v4 (mirrors objstor-uploader-s3) ──────────────

fn build_url(endpoint: &str, path: &str, query: &str) -> String {
    let base = endpoint.trim_end_matches('/');
    if query.is_empty() {
        format!("{base}{path}")
    } else {
        format!("{base}{path}?{query}")
    }
}

fn canonical_query_string(query: &[(String, String)]) -> String {
    fndn_prim::sigv4::canonical_query(query)
}

#[allow(clippy::too_many_arguments)]
fn sign_v4(
    method: &str,
    path: &str,
    canonical_query: &str,
    headers: &[(String, String)],
    payload_hash: &str,
    access_key: &str,
    secret_key: &str,
    region: &str,
    service: &str,
    now: DateTime<Utc>,
) -> String {
    // fndn_prim::sigv4: the fleet's one SigV4 signer
    let creds = fndn_prim::sigv4::Credentials::new(access_key, secret_key);
    let time = fndn_prim::sigv4::AmzDate::from_unix(now.timestamp());
    fndn_prim::sigv4::authorization_for(method, path, canonical_query, headers, payload_hash, &creds, region, service, &time)
}

pub(crate) fn uri_encode(s: &str, encode_slash: bool) -> String {
    fndn_prim::sigv4::uri_encode(s, encode_slash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mockito::{Matcher, Server};

    fn cfg(url: &str, bucket: &str) -> S3Config {
        S3Config {
            endpoint: url.into(),
            region: "us-east-1".into(),
            access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
            bucket: bucket.into(),
            path_style: true,
            profile: String::new(),
        }
    }

    fn store(url: &str, bucket: &str) -> S3Storage {
        S3Storage::with_client(cfg(url, bucket), Client::new())
    }

    #[test]
    fn put_object_signs_and_succeeds() {
        let mut server = Server::new();
        let m = server
            .mock("PUT", "/b/dir/obj")
            .match_header("authorization", Matcher::Regex("AWS4-HMAC-SHA256.*".into()))
            .match_header("x-amz-content-sha256", Matcher::Any)
            .with_status(200)
            .create();
        let s = store(&server.url(), "b");
        let stats = s.put_object("dir/obj", b"hello").unwrap();
        assert_eq!(stats.bytes_written, 5);
        assert_eq!(stats.objects_written, 1);
        m.assert();
        assert_eq!(s.stats().objects_written, 1);
        assert_eq!(s.stats().bytes_written, 5);
    }

    /// THE PART IS NEVER UNDER THE PROFILE'S FLOOR, and rises where the
    /// object would need more parts than the endpoint takes (the scope's P4).
    #[test]
    fn a_part_is_the_profiles_floor_raised_to_fit_the_object() {
        let s = store("http://127.0.0.1:1", "b");
        let mut p = base_stor::s3_profile::S3Profile::named("rgw");
        p.multipart_floor = 1000;
        p.max_parts = 10;
        let s = s.with_profile(p);
        // a small object: the floor decides, and one part carries it
        assert_eq!(s.part_size(1500), 1000);
        // an object that would need 15 parts of the floor takes 10 bigger ones
        assert_eq!(s.part_size(15_000), 1500);
        // never zero, whatever a profile says
        let z = store("http://127.0.0.1:1", "b").with_profile({
            let mut p = base_stor::s3_profile::S3Profile::named("generic");
            p.multipart_floor = 0;
            p.max_parts = 0;
            p
        });
        assert_eq!(z.part_size(10), 10);
    }

    /// A BODY ABOVE THE SINGLE-PUT BOUND IS UPLOADED IN PARTS: create, one
    /// request per part, complete — and the parts are the profile's floor.
    #[test]
    fn a_body_above_the_single_put_bound_goes_up_in_parts() {
        let mut server = Server::new();
        let create = server
            .mock("POST", "/b/big")
            .match_query(Matcher::UrlEncoded("uploads".into(), String::new()))
            .with_status(200)
            .with_body("<InitiateMultipartUploadResult><UploadId>u-1</UploadId></InitiateMultipartUploadResult>")
            .create();
        let part1 = server
            .mock("PUT", "/b/big")
            .match_query(Matcher::AllOf(vec![
                Matcher::UrlEncoded("partNumber".into(), "1".into()),
                Matcher::UrlEncoded("uploadId".into(), "u-1".into()),
            ]))
            .with_status(200)
            .with_header("etag", "\"aaa\"")
            .create();
        let part2 = server
            .mock("PUT", "/b/big")
            .match_query(Matcher::AllOf(vec![
                Matcher::UrlEncoded("partNumber".into(), "2".into()),
                Matcher::UrlEncoded("uploadId".into(), "u-1".into()),
            ]))
            .with_status(200)
            .with_header("etag", "\"bbb\"")
            .create();
        let done = server
            .mock("POST", "/b/big")
            .match_query(Matcher::UrlEncoded("uploadId".into(), "u-1".into()))
            .with_status(200)
            .with_body("<CompleteMultipartUploadResult><ETag>\"ccc-2\"</ETag></CompleteMultipartUploadResult>")
            .create();

        let mut p = base_stor::s3_profile::S3Profile::named("rgw");
        p.multipart_floor = 8;
        p.max_parts = 10_000;
        let s = store(&server.url(), "b").with_profile(p).with_single_put_max(10);
        let stats = s.put_object("big", b"0123456789abcd").unwrap();

        create.assert();
        part1.assert();
        part2.assert();
        done.assert();
        assert_eq!(stats.bytes_written, 14, "the whole object, once");
        assert_eq!(stats.objects_written, 1);
    }

    /// A STREAM LONGER THAN ONE PART GOES UP IN PARTS READ ONE AT A TIME,
    /// a stream that fits in one part in one PUT — whatever the single-PUT bound.
    #[test]
    fn a_stream_goes_up_in_parts_of_the_profiles_size() {
        let mut server = Server::new();
        let create = server
            .mock("POST", "/b/s")
            .match_query(Matcher::UrlEncoded("uploads".into(), String::new()))
            .with_status(200)
            .with_body("<InitiateMultipartUploadResult><UploadId>u-9</UploadId></InitiateMultipartUploadResult>")
            .create();
        let mut parts = Vec::new();
        for (n, body) in [(1, "01234567"), (2, "89abcdef"), (3, "gh")] {
            parts.push(
                server
                    .mock("PUT", "/b/s")
                    .match_query(Matcher::AllOf(vec![
                        Matcher::UrlEncoded("partNumber".into(), n.to_string()),
                        Matcher::UrlEncoded("uploadId".into(), "u-9".into()),
                    ]))
                    .match_body(body)
                    .with_status(200)
                    .with_header("etag", &format!("\"e{n}\""))
                    .create(),
            );
        }
        let done = server
            .mock("POST", "/b/s")
            .match_query(Matcher::UrlEncoded("uploadId".into(), "u-9".into()))
            .match_body(Matcher::Regex("<PartNumber>3</PartNumber><ETag>\"e3\"</ETag>".into()))
            .with_status(200)
            .with_body("<CompleteMultipartUploadResult/>")
            .create();
        let single = server.mock("PUT", "/b/small").match_body("tiny").with_status(200).create();

        let mut p = base_stor::s3_profile::S3Profile::named("rgw");
        p.multipart_floor = 8;
        p.max_parts = 10_000;
        let s = store(&server.url(), "b").with_profile(p);
        let st = s.put_object_stream("s", &mut &b"0123456789abcdefgh"[..], Some(18)).unwrap();
        create.assert();
        for m in &parts {
            m.assert();
        }
        done.assert();
        assert_eq!(st.bytes_written, 18);
        s.put_object_stream("small", &mut &b"tiny"[..], None).unwrap();
        single.assert();
    }

    #[test]
    fn an_exact_part_stream_goes_in_one_put() {
        let mut server = Server::new();
        let one = server.mock("PUT", "/b/x").match_body("01234567").with_status(200).create();
        let mut p = base_stor::s3_profile::S3Profile::named("rgw");
        p.multipart_floor = 8;
        let s = store(&server.url(), "b").with_profile(p);
        assert_eq!(s.put_object_stream("x", &mut &b"01234567"[..], Some(8)).unwrap().bytes_written, 8);
        one.assert();
    }

    #[test]
    fn get_object_reader_streams_the_body() {
        let mut server = Server::new();
        let _m = server.mock("GET", "/b/k").with_status(200).with_body("streamed-bytes").create();
        let _n = server.mock("GET", "/b/none").with_status(404).create();
        let s = store(&server.url(), "b");
        let mut r = s.get_object_reader("k").unwrap().unwrap();
        let mut out = String::new();
        std::io::Read::read_to_string(&mut r, &mut out).unwrap();
        assert_eq!(out, "streamed-bytes");
        assert_eq!(s.stats().bytes_read, 14);
        assert!(s.get_object_reader("none").unwrap().is_none());
    }

    #[test]
    fn server_side_encryption_rides_on_object_writes_never_on_parts() {
        let mut server = Server::new();
        let single = server
            .mock("PUT", "/b/one")
            .match_header("x-amz-server-side-encryption", "aws:kms")
            .match_header("x-amz-server-side-encryption-aws-kms-key-id", "k-1")
            .with_status(200)
            .create();
        let create = server
            .mock("POST", "/b/big")
            .match_query(Matcher::UrlEncoded("uploads".into(), String::new()))
            .match_header("x-amz-server-side-encryption", "aws:kms")
            .with_status(200)
            .with_body("<InitiateMultipartUploadResult><UploadId>u</UploadId></InitiateMultipartUploadResult>")
            .create();
        let parts = server
            .mock("PUT", "/b/big")
            .match_query(Matcher::UrlEncoded("partNumber".into(), "1".into()))
            .match_header("x-amz-server-side-encryption", Matcher::Missing)
            .with_status(200)
            .with_header("etag", "\"p\"")
            .create();
        let _p2 = server.mock("PUT", "/b/big").match_query(Matcher::UrlEncoded("partNumber".into(), "2".into())).match_header("x-amz-server-side-encryption", Matcher::Missing).with_status(200).with_header("etag", "\"q\"").create();
        let _done = server.mock("POST", "/b/big").match_query(Matcher::UrlEncoded("uploadId".into(), "u".into())).with_status(200).with_body("<CompleteMultipartUploadResult/>").create();
        let mut p = base_stor::s3_profile::S3Profile::named("rgw");
        p.multipart_floor = 4;
        let s = store(&server.url(), "b").with_profile(p).with_single_put_max(4).with_server_side_encryption(ServerSideEncryption::parse("aws:kms:k-1").unwrap());
        s.put_object("one", b"abc").unwrap();
        s.put_object("big", b"0123456").unwrap();
        single.assert();
        create.assert();
        parts.assert();
        assert_eq!(ServerSideEncryption::parse("AES256").unwrap(), ServerSideEncryption::S3Managed);
        assert!(ServerSideEncryption::parse("rot13").is_err());
    }

    /// A COMPLETE THAT FAILS INSIDE A 200 IS A FAILURE: S3 answers the
    /// completion with a 200 whose body carries the error, and a reader must
    /// not be told the object is there.
    #[test]
    fn a_complete_that_carries_an_error_in_a_200_fails() {
        let mut server = Server::new();
        let _c = server
            .mock("POST", "/b/big")
            .match_query(Matcher::UrlEncoded("uploads".into(), String::new()))
            .with_status(200)
            .with_body("<InitiateMultipartUploadResult><UploadId>u-2</UploadId></InitiateMultipartUploadResult>")
            .create();
        let _p = server
            .mock("PUT", "/b/big")
            .match_query(Matcher::Any)
            .with_status(200)
            .with_header("etag", "\"aaa\"")
            .create();
        let _d = server
            .mock("POST", "/b/big")
            .match_query(Matcher::UrlEncoded("uploadId".into(), "u-2".into()))
            .with_status(200)
            .with_body("<Error><Code>InternalError</Code></Error>")
            .create();
        let mut p = base_stor::s3_profile::S3Profile::named("rgw");
        p.multipart_floor = 64;
        let s = store(&server.url(), "b").with_profile(p).with_single_put_max(4);
        let err = s.put_object("big", b"01234567").unwrap_err().to_string();
        assert!(err.contains("InternalError"), "{err}");
    }

    /// THE PROFILE'S RETRIES ARE KEPT ON THE WRITE SIDE: a 503 is met again,
    /// a 403 is an answer and is not.
    #[test]
    fn a_5xx_is_retried_and_a_403_is_not() {
        let mut server = Server::new();
        let busy = server.mock("PUT", "/b/k").with_status(503).expect(1).create();
        let ok = server.mock("PUT", "/b/k").with_status(200).expect(1).create();
        let mut p = base_stor::s3_profile::S3Profile::named("generic");
        p.retry_tries = 3;
        p.retry_backoff_ms = 1;
        let s = store(&server.url(), "b").with_profile(p.clone());
        s.put_object("k", b"x").unwrap();
        busy.assert();
        ok.assert();

        let mut server2 = Server::new();
        let denied = server2.mock("PUT", "/b/k").with_status(403).expect(1).create();
        let s2 = store(&server2.url(), "b").with_profile(p);
        assert!(s2.put_object("k", b"x").is_err());
        denied.assert();
    }

    #[test]
    fn the_lock_of_an_object_is_what_the_store_answers() {
        let mut server = Server::new();
        let s = store(&server.url(), "b");
        let mut mocks = Vec::new();
        let mut on = |path: &str, query: &str, status: usize, body: &str| {
            mocks.push(server.mock("GET", path).match_query(Matcher::Exact(query.into())).with_status(status).with_body(body).create());
        };
        on("/b/p/1", "retention=", 200, "<Retention><Mode>COMPLIANCE</Mode><RetainUntilDate>2026-12-31T00:00:00.000Z</RetainUntilDate></Retention>");
        on("/b/p/1", "legal-hold=", 404, "<Error><Code>NoSuchObjectLockConfiguration</Code></Error>");
        on("/b/p/2", "retention=", 404, "<Error><Code>NoSuchObjectLockConfiguration</Code></Error>");
        on("/b/p/2", "legal-hold=", 200, "<LegalHold><Status>ON</Status></LegalHold>");
        on("/b/p/3", "retention=", 403, "<Error><Code>AccessDenied</Code></Error>");
        on("/b/p/4", "retention=", 404, "<Error><Code>NoSuchKey</Code></Error>");
        on("/b/p/5", "retention=", 200, "<Retention><Mode>GOVERNANCE</Mode><RetainUntilDate>soon</RetainUntilDate></Retention>");
        let until = fndn_prim::time::parse_rfc3339("2026-12-31T00:00:00Z").unwrap();
        let l = s.object_lock("p/1").unwrap();
        assert_eq!(l, ObjectLock { mode: Some(WormMode::Compliance), retain_until: Some(until), legal_hold: false });
        assert!(l.stands(until - 1) && !l.stands(until));
        let l = s.object_lock("p/2").unwrap();
        assert!(l.legal_hold && l.mode.is_none() && l.stands(i64::MAX));
        // refused, gone or unreadable is never "not locked"
        for k in ["p/3", "p/4", "p/5"] {
            assert!(s.object_lock(k).is_err(), "{k}");
        }
    }

    #[test]
    fn a_bucket_says_whether_it_locks_objects() {
        for (status, body, want) in [
            (200, "<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled></ObjectLockConfiguration>", Some(true)),
            (200, "<ObjectLockConfiguration></ObjectLockConfiguration>", Some(false)),
            (404, "<Error><Code>ObjectLockConfigurationNotFoundError</Code></Error>", Some(false)),
            (404, "<Error><Code>NoSuchBucket</Code></Error>", None),
            (501, "", Some(false)),
            (403, "<Error><Code>AccessDenied</Code></Error>", None),
        ] {
            let mut server = Server::new();
            let _m = server.mock("GET", "/b").match_query(Matcher::Exact("object-lock=".into())).with_status(status).with_body(body).create();
            assert_eq!(store(&server.url(), "b").has_object_lock().ok(), want, "{status} {body}");
        }
    }

    #[test]
    fn versions_are_listed_over_the_pages_and_one_is_deleted_by_its_id() {
        let mut server = Server::new();
        let _p2 = server
            .mock("GET", "/b")
            .match_query(Matcher::UrlEncoded("key-marker".into(), "c/k".into()))
            .with_body("<R><IsTruncated>false</IsTruncated><DeleteMarker><Key>c/k</Key><VersionId>v2</VersionId><IsLatest>true</IsLatest></DeleteMarker></R>")
            .create();
        let _p1 = server
            .mock("GET", "/b")
            .match_query(Matcher::Regex("^max-keys=[0-9]+&prefix=c%2F&versions=$".into()))
            .with_body("<R><IsTruncated>true</IsTruncated><NextKeyMarker>c/k</NextKeyMarker><NextVersionIdMarker>v1</NextVersionIdMarker><Version><Key>c/k</Key><VersionId>v1</VersionId><IsLatest>false</IsLatest></Version></R>")
            .create();
        let _d = server.mock("DELETE", "/b/c/k").match_query(Matcher::Exact("versionId=v1".into())).with_status(403).create();
        let s = store(&server.url(), "b");
        let v = s.list_versions("c/").unwrap();
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v[0].version == "v1" && !v[0].latest && v[1].delete_marker && v[1].latest);
        assert!(s.delete_version("c/k", "v1").unwrap_err().to_string().contains("403"));
    }

    #[test]
    fn put_object_worm_sends_object_lock_headers() {
        use crate::backend::{WormLock, WormMode};
        let mut server = Server::new();
        let m = server
            .mock("PUT", "/b/dir/obj")
            .match_header("authorization", Matcher::Regex("AWS4-HMAC-SHA256.*".into()))
            .match_header("x-amz-object-lock-mode", "COMPLIANCE")
            .match_header(
                "x-amz-object-lock-retain-until-date",
                "2026-07-10T00:00:00Z",
            )
            // the SHA-256 of `hello`, as S3 demands it with a lock
            .match_header("x-amz-checksum-sha256", "LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ=")
            .with_status(200)
            .create();
        let s = store(&server.url(), "b");
        let lock = WormLock {
            mode: WormMode::Compliance,
            retain_until: "2026-07-10T00:00:00Z".into(),
        };
        let stats = s.put_object_worm("dir/obj", b"hello", &lock).unwrap();
        assert_eq!(stats.bytes_written, 5);
        m.assert(); // the mock only matches when the object-lock headers are present + signed
    }

    #[test]
    fn get_object_returns_bytes() {
        let mut server = Server::new();
        let _m = server
            .mock("GET", "/b/k")
            .with_status(200)
            .with_body("payload-bytes")
            .create();
        let s = store(&server.url(), "b");
        let got = s.get_object("k").unwrap();
        assert_eq!(got.as_deref(), Some(&b"payload-bytes"[..]));
        assert_eq!(s.stats().objects_read, 1);
        assert_eq!(s.stats().bytes_read, 13);
    }

    #[test]
    fn get_object_404_is_none() {
        let mut server = Server::new();
        let _m = server.mock("GET", "/b/missing").with_status(404).create();
        let s = store(&server.url(), "b");
        assert!(s.get_object("missing").unwrap().is_none());
    }

    #[test]
    fn head_object_existence() {
        let mut server = Server::new();
        let _present = server.mock("HEAD", "/b/here").with_status(200).create();
        let _absent = server.mock("HEAD", "/b/gone").with_status(404).create();
        let s = store(&server.url(), "b");
        assert!(s.head_object("here").unwrap());
        assert!(!s.head_object("gone").unwrap());
    }

    #[test]
    fn delete_object_is_idempotent() {
        let mut server = Server::new();
        let _m = server
            .mock("DELETE", Matcher::Regex(r"^/b/.*".into()))
            .with_status(204)
            .expect_at_least(1)
            .create();
        let s = store(&server.url(), "b");
        // Both an existing and a missing key delete cleanly.
        s.delete_object("present").unwrap();
        s.delete_object("missing").unwrap();
    }

    #[test]
    fn list_prefix_parses_keys() {
        let mut server = Server::new();
        let body = r#"<?xml version="1.0"?>
<ListBucketResult>
  <Name>b</Name>
  <Prefix>chain/</Prefix>
  <KeyCount>2</KeyCount>
  <IsTruncated>false</IsTruncated>
  <Contents><Key>chain/a</Key><Size>1</Size></Contents>
  <Contents><Key>chain/sub/b</Key><Size>2</Size></Contents>
</ListBucketResult>"#;
        let _m = server
            .mock("GET", Matcher::Regex(r"^/b\?.*list-type=2.*".into()))
            .with_status(200)
            .with_body(body)
            .create();
        let s = store(&server.url(), "b");
        let mut keys = s.list_prefix("chain/").unwrap();
        keys.sort();
        assert_eq!(keys, vec!["chain/a", "chain/sub/b"]);
    }

    #[test]
    fn list_prefix_follows_continuation_token() {
        let mut server = Server::new();
        // First page: truncated, hands back a token.
        let page1 = r#"<ListBucketResult>
  <IsTruncated>true</IsTruncated>
  <NextContinuationToken>TOKEN-2</NextContinuationToken>
  <Contents><Key>p/1</Key></Contents>
</ListBucketResult>"#;
        let page2 = r#"<ListBucketResult>
  <IsTruncated>false</IsTruncated>
  <Contents><Key>p/2</Key></Contents>
</ListBucketResult>"#;
        // Page 1: the first request has no continuation-token (exact
        // query). Page 2: distinguished by the continuation-token.
        let _m1 = server
            .mock("GET", "/b")
            // the listing now carries the profile's page size
            .match_query(Matcher::Regex(r"^list-type=2&max-keys=\d+&prefix=p$".into()))
            .with_status(200)
            .with_body(page1)
            .create();
        let _m2 = server
            .mock("GET", "/b")
            .match_query(Matcher::UrlEncoded("continuation-token".into(), "TOKEN-2".into()))
            .with_status(200)
            .with_body(page2)
            .create();
        let s = store(&server.url(), "b");
        let mut keys = s.list_prefix("p").unwrap();
        keys.sort();
        assert_eq!(keys, vec!["p/1", "p/2"]);
    }

    /// A slow line: the answer and each piece of the body come later than the
    /// client's own limit, and the transfer is no error.
    #[test]
    fn a_slow_transfer_is_no_failed_one() {
        use crate::web::tests::slow_store;
        use std::time::Duration;
        let impatient = || Client::builder().timeout(Duration::from_millis(200)).build().unwrap();
        let mut once = base_stor::s3_profile::S3Profile::named("generic");
        once.retry_tries = 1;
        let at = |url: String| S3Storage::with_client(cfg(&url, "b"), impatient()).with_profile(once.clone());
        at(slow_store(Duration::from_millis(500), Duration::ZERO, 0)).put_object("k", b"x").unwrap();
        let s = at(slow_store(Duration::ZERO, Duration::from_millis(300), 3));
        assert_eq!(s.get_object("k").unwrap().unwrap(), b"datadatadata");
    }

    /// MORE FOLLOWS, AND NOT WHERE: a part of the list is not the whole.
    #[test]
    fn a_list_cut_off_is_an_error() {
        for page in ["", "<NextContinuationToken/>", "<NextContinuationToken>T</NextContinuationToken>"] {
            let mut server = Server::new();
            let _m = server
                .mock("GET", "/b")
                .match_query(Matcher::Any)
                .with_status(200)
                .with_body(format!("<ListBucketResult><IsTruncated>true</IsTruncated>{page}<Contents><Key>p/1</Key></Contents></ListBucketResult>"))
                .create();
            let s = store(&server.url(), "b");
            assert!(s.list_prefix("p").unwrap_err().to_string().contains("cut off"), "{page}");
            assert!(s.list_objects("p").is_err(), "{page}");
            assert!(s.list_tree("p").is_err(), "{page}");
        }
    }

    /// The completion was done and its answer lost: the repeat hears "no such
    /// upload", the object is there. Not so when the object there is another.
    #[test]
    fn a_completion_whose_answer_was_lost_is_done() {
        // md5("") twice: the parts' ETags as a store without encryption gives them
        let tag = "d41d8cd98f00b204e9800998ecf8427e";
        let whole = {
            use md5::Digest;
            hex::encode(md5::Md5::digest(hex::decode(tag.repeat(2)).unwrap()))
        };
        for (etag, len, lost, fine) in [
            (format!("\"{whole}-2\""), "14", false, true),
            ("\"0123-2\"".into(), "14", true, true),
            ("\"0123-2\"".into(), "14", false, false),
            ("\"0123-3\"".into(), "14", true, false),
            (format!("\"{whole}-2\""), "15", true, false),
        ] {
            let mut server = Server::new();
            let id = |n: &str| Matcher::UrlEncoded("uploadId".into(), n.into());
            let _c = server
                .mock("POST", "/b/big")
                .match_query(Matcher::UrlEncoded("uploads".into(), String::new()))
                .with_body("<InitiateMultipartUploadResult><UploadId>u</UploadId></InitiateMultipartUploadResult>")
                .create();
            let _p = server.mock("PUT", "/b/big").match_query(Matcher::Any).with_header("etag", &format!("\"{tag}\"")).create();
            // (of the mocks that still wait for a call the oldest answers)
            let _lost = lost.then(|| server.mock("POST", "/b/big").match_query(id("u")).with_status(503).expect(1).create());
            let _gone = server.mock("POST", "/b/big").match_query(id("u")).with_status(404).with_body("<Error><Code>NoSuchUpload</Code></Error>").create();
            let _h = server.mock("HEAD", "/b/big").with_header("etag", &etag).with_header("content-length", len).create();
            let abort = server.mock("DELETE", "/b/big").match_query(id("u")).with_status(204).expect(usize::from(!fine)).create();
            let mut p = base_stor::s3_profile::S3Profile::named("rgw");
            (p.multipart_floor, p.retry_tries, p.retry_backoff_ms) = (8, 3, 1);
            let s = store(&server.url(), "b").with_profile(p).with_single_put_max(10);
            let r = s.put_object("big", b"0123456789abcd");
            assert_eq!(r.is_ok(), fine, "{etag} {len} {lost}: {r:?}");
            abort.assert();
        }
    }

    #[test]
    fn list_prefix_xml_unescapes_keys() {
        let mut server = Server::new();
        let body = r#"<ListBucketResult><IsTruncated>false</IsTruncated>
<Contents><Key>a&amp;b/c</Key></Contents></ListBucketResult>"#;
        let _m = server
            .mock("GET", Matcher::Regex(r"^/b\?.*".into()))
            .with_status(200)
            .with_body(body)
            .create();
        let s = store(&server.url(), "b");
        assert_eq!(s.list_prefix("").unwrap(), vec!["a&b/c"]);
    }

    #[test]
    fn put_auth_error_surfaces_backend_error() {
        let mut server = Server::new();
        let _m = server
            .mock("PUT", "/b/x")
            .with_status(403)
            .with_body("<Error>SignatureDoesNotMatch</Error>")
            .create();
        let s = store(&server.url(), "b");
        let err = s.put_object("x", b"y").unwrap_err();
        match err {
            StorageError::Backend(msg) => assert!(msg.contains("auth rejected (HTTP 403)")),
            other => panic!("expected Backend, got {other:?}"),
        }
    }

    #[test]
    fn put_server_error_surfaces_backend_error() {
        let mut server = Server::new();
        let _m = server.mock("PUT", "/b/x").with_status(500).with_body("boom").create();
        let s = store(&server.url(), "b");
        let err = s.put_object("x", b"y").unwrap_err();
        assert!(matches!(err, StorageError::Backend(m) if m.contains("HTTP 500")));
    }

    #[test]
    fn virtual_host_style_path() {
        let mut server = Server::new();
        let _m = server.mock("PUT", "/k").with_status(200).create();
        let mut c = cfg(&server.url(), "b");
        c.path_style = false;
        let s = S3Storage::with_client(c, Client::new());
        s.put_object("k", b"z").unwrap();
    }

    #[test]
    fn key_with_spaces_is_url_encoded() {
        let mut server = Server::new();
        let _m = server.mock("PUT", "/b/a%20b/c.txt").with_status(200).create();
        let s = store(&server.url(), "b");
        s.put_object("a b/c.txt", b"x").unwrap();
    }

    #[test]
    fn rejects_bad_keys() {
        let s = store("http://localhost:1", "b");
        assert!(matches!(s.put_object("", b"x"), Err(StorageError::InvalidKey(_))));
        assert!(matches!(s.put_object("/abs", b"x"), Err(StorageError::InvalidKey(_))));
        assert!(matches!(s.put_object("a/../b", b"x"), Err(StorageError::InvalidKey(_))));
    }

    #[test]
    fn round_trips_through_dyn_storage() {
        let mut server = Server::new();
        let _put = server.mock("PUT", "/b/k").with_status(200).create();
        let _get = server.mock("GET", "/b/k").with_status(200).with_body("v").create();
        let s = store(&server.url(), "b");
        let dyn_s: &dyn Storage = &s;
        assert!(dyn_s.root_path().is_none());
        assert_eq!(dyn_s.flavor(), PosixFsFlavor::Generic);
        dyn_s.put_object("k", b"v").unwrap();
        assert_eq!(dyn_s.get_object("k").unwrap().as_deref(), Some(&b"v"[..]));
    }

    #[test]
    fn new_rejects_bad_endpoint_scheme() {
        let mut c = cfg("ftp://nope", "b");
        c.endpoint = "ftp://nope".into();
        assert!(matches!(S3Storage::new(c), Err(StorageError::Backend(_))));
    }

    #[test]
    fn config_redacts_secret() {
        let c = cfg("http://x", "b");
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("wJalrXUtnFEMI"));
    }
}

/// `rfc3339_to_unix` before `fndn_prim::time` (the old copy) against the primitive over
/// the shared corpus: the answers differ only by the expected divergences.
#[cfg(test)]
mod civil_differential_rfc3339_to_unix {
    #[allow(unused_imports)]
    use super::*;

    fn legacy_rfc3339_to_unix(s: &str) -> i64 {
        let s = s.trim_end_matches('Z');
        let (date, time) = match s.split_once('T') {
            Some(x) => x,
            None => return 0,
        };
        let d: Vec<i64> = date.split('-').filter_map(|x| x.parse().ok()).collect();
        let t: Vec<i64> = time.split('.').next().unwrap_or("").split(':').filter_map(|x| x.parse().ok()).collect();
        if d.len() != 3 || t.len() != 3 {
            return 0;
        }
        let (y, m, day) = (d[0], d[1], d[2]);
        // days from civil (Howard Hinnant)
        let y2 = if m <= 2 { y - 1 } else { y };
        let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
        let yoe = y2 - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        days * 86_400 + t[0] * 3_600 + t[1] * 60 + t[2]
    }

    #[test]
    fn same_as_before() {
        fndn_prim::fixtures::assert_reader_divergences("civil", "op/base lib/stor-read s3.rs rfc3339_to_unix", &fndn_prim::fixtures::rfc3339_texts(), |s| legacy_rfc3339_to_unix(s), |s| super::rfc3339_to_unix(s), &[("offset", "an offset is ignored"), ("separator", "a space or lower-case t"), ("malformed", "trailing text")]);
    }
}
