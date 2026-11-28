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
//! AWS Sig v4 (`AWS4-HMAC-SHA256`), hand-rolled to keep the dependency
//! footprint small (no `aws-sdk-s3` / `aws-sigv4` transitive stack) —
//! the same primitives as `objstor-uploader-s3` / `objstor-walker-s3`,
//! covering the four [`Storage`] verbs (PUT / GET / HEAD / DELETE) plus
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
//! - Large-object multipart upload is out of scope here (this backend
//!   writes PKMG chain artifacts — metadata + bounded containers — via
//!   single PUT). Multipart lives in `objstor-uploader-s3`.

#![forbid(unsafe_code)]

use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use stor_ioc::PosixFsFlavor;

use crate::backend::{Storage, StorageError, StorageStats, WormLock};

type HmacSha256 = Hmac<Sha256>;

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
}

/// THE SINGLE-PUT CEILING S3 ITSELF SETS: five gibibytes. A container above
/// it cannot be written with one request by any implementation, so the
/// publish uploads it in parts.
pub const SINGLE_PUT_MAX: u64 = 5 * 1024 * 1024 * 1024;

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
        let client = Client::builder()
            .build()
            .map_err(|e| StorageError::Backend(format!("http client build: {e}")))?;
        Ok(Self::with_client(config, client))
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
        if key.contains("..") {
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

    /// Sign + send, PACED AND RETRIED under the profile (the scope's P4). A
    /// transport error and a 429/5xx are met the way the walker meets them:
    /// `retry_tries` attempts with an exponential backoff from
    /// `retry_backoff_ms`. Every method this backend uses is idempotent —
    /// a PUT of the same key with the same body, a DELETE, a read — so a
    /// retried request cannot write something twice.
    fn send(
        &self,
        method: &str,
        path: &str,
        query: &str,
        payload_hash: &str,
        body: Vec<u8>,
        extra: &[(&str, String)],
    ) -> Result<reqwest::blocking::Response, StorageError> {
        let tries = self.profile.retry_tries.max(1);
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            self.pace();
            let last = attempt >= tries;
            match self.send_once(method, path, query, payload_hash, body.clone(), extra) {
                Ok(resp) if last || !worth_retrying(resp.status().as_u16()) => return Ok(resp),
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
        req.send()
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

    /// Upload one object in parts: create, send each part, complete. A failure
    /// anywhere aborts the upload, so a gateway is never left holding the
    /// parts of an object that will never exist.
    fn put_multipart(
        &self,
        key: &str,
        data: &[u8],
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

        let run = || -> Result<Vec<(u32, String)>, StorageError> {
            let size = self.part_size(data.len() as u64) as usize;
            let mut tags = Vec::new();
            for (i, chunk) in data.chunks(size).enumerate() {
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

        let mut xml = String::from("<CompleteMultipartUpload>");
        for (n, etag) in &tags {
            xml.push_str(&format!(
                "<Part><PartNumber>{n}</PartNumber><ETag>{}</ETag></Part>",
                etag.replace('&', "&amp;").replace('<', "&lt;")
            ));
        }
        xml.push_str("</CompleteMultipartUpload>");
        let q = canonical_query_string(&[("uploadId".into(), upload_id.clone())]);
        let hash = hex::encode(Sha256::digest(xml.as_bytes()));
        let resp = self.send("POST", &path, &q, &hash, xml.into_bytes(), &[])?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(http_error(status, resp));
        }
        // A COMPLETE THAT FAILED WITH A 200 (S3 answers the completion with a
        // 200 whose BODY carries the error): the object is not there, and a
        // reader must not be told it is.
        let done = resp
            .text()
            .map_err(|e| StorageError::Backend(format!("complete multipart {key}: {e}")))?;
        if done.contains("<Error>") {
            let code = extract_tag(&done, "Code").unwrap_or_else(|| "Error".into());
            return Err(StorageError::Backend(format!(
                "complete multipart {key}: {code}"
            )));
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
            match (is_truncated(&body), next_continuation_token(&body)) {
                (true, Some(token)) => continuation = Some(token),
                _ => break,
            }
        }
        Ok(out)
    }

}

impl Storage for S3Storage {
    fn root_path(&self) -> Option<&Path> {
        None
    }

    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError> {
        self.put_inner(key, data, &[])
    }

    fn put_object_worm(
        &self,
        key: &str,
        data: &[u8],
        lock: &WormLock,
    ) -> Result<StorageStats, StorageError> {
        // Apply the object lock at write time via the standard S3 Object Lock
        // headers (the bucket must have Object Lock enabled).
        let extra = [
            ("x-amz-object-lock-mode", lock.mode.as_s3().to_string()),
            (
                "x-amz-object-lock-retain-until-date",
                lock.retain_until.clone(),
            ),
        ];
        self.put_inner(key, data, &extra)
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
        let bytes = resp
            .bytes()
            .map_err(|e| StorageError::Backend(format!("read body for {key}: {e}")))?
            .to_vec();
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
        let bytes = resp
            .bytes()
            .map_err(|e| StorageError::Backend(format!("read range body for {key}: {e}")))?
            .to_vec();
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
            match (is_truncated(&body), next_continuation_token(&body)) {
                (true, Some(token)) => continuation = Some(token),
                _ => break,
            }
        }
        Ok(out)
    }

    fn flavor(&self) -> PosixFsFlavor {
        PosixFsFlavor::Generic
    }

    fn stats(&self) -> StorageStats {
        self.stats.lock().map(|s| *s).unwrap_or_default()
    }
}

// ─── HTTP error mapping ──────────────────────────────────────────

fn http_error(status: u16, resp: reqwest::blocking::Response) -> StorageError {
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

/// `YYYY-MM-DDTHH:MM:SS[.fff]Z` → Unix seconds; 0 when it does not parse.
fn rfc3339_to_unix(s: &str) -> i64 {
    fndn_prim::time::parse_rfc3339_or_utc(s).unwrap_or(0)
}

/// WHAT IS WORTH ANOTHER ATTEMPT: the gateway saying "too many" (429) or
/// "not now" (500, 502, 503, 504). Everything else — a 403, a 404, a
/// malformed request — is an answer, and repeating it only costs time.
fn worth_retrying(status: u16) -> bool {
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

fn next_continuation_token(body: &str) -> Option<String> {
    extract_tag(body, "NextContinuationToken").map(|v| xml_unescape(&v))
}

fn extract_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

fn xml_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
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
    let mut sorted: Vec<(String, String)> = query
        .iter()
        .map(|(k, v)| (uri_encode(k, true), uri_encode(v, true)))
        .collect();
    sorted.sort();
    let mut out = String::new();
    for (i, (k, v)) in sorted.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        out.push_str(k);
        out.push('=');
        out.push_str(v);
    }
    out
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
    let date = now.format("%Y%m%d").to_string();
    let datetime = now.format("%Y%m%dT%H%M%SZ").to_string();

    let mut sorted: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| (k.to_lowercase(), v.trim().to_string()))
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut canonical_headers = String::new();
    let mut signed_headers = String::new();
    for (i, (k, v)) in sorted.iter().enumerate() {
        canonical_headers.push_str(k);
        canonical_headers.push(':');
        canonical_headers.push_str(v);
        canonical_headers.push('\n');
        if i > 0 {
            signed_headers.push(';');
        }
        signed_headers.push_str(k);
    }

    let canonical_request = format!(
        "{method}\n{path}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let canonical_hash = hex::encode(Sha256::digest(canonical_request.as_bytes()));

    let scope = format!("{date}/{region}/{service}/aws4_request");
    let string_to_sign = format!("AWS4-HMAC-SHA256\n{datetime}\n{scope}\n{canonical_hash}");

    let signing_key = derive_signing_key(secret_key, &date, region, service);
    let signature = hex::encode(hmac_sha256(&signing_key, string_to_sign.as_bytes()));

    format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{scope},SignedHeaders={signed_headers},Signature={signature}"
    )
}

fn derive_signing_key(secret: &str, date: &str, region: &str, service: &str) -> Vec<u8> {
    let k_date = hmac_sha256(format!("AWS4{secret}").as_bytes(), date.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    hmac_sha256(&k_service, b"aws4_request")
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// AWS Sig v4 URI encoding. Same rules as the objstor S3 crates.
fn uri_encode(s: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let unreserved =
            b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' || b == b'~';
        if unreserved {
            out.push(b as char);
        } else if b == b'/' && !encode_slash {
            out.push('/');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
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
