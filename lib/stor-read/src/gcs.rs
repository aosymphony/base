//! NATIVE GOOGLE CLOUD STORAGE — a [`Storage`] over the GCS JSON API.
//!
//! - Writes: one `uploadType=media` upload up to the part size, else a
//!   **resumable upload** sent in parts (multiples of 256 KiB, one part in
//!   memory) — streams included. Reads: `alt=media` (ranges by `Range`),
//!   existence by the object's metadata, listings over `pageToken`.
//! - Authorisation by OAuth 2.0 bearer token, from one of: a token the
//!   caller resolved ([`GcsAuth::Token`]), a **service account key**
//!   (JSON; an RS256-signed JWT exchanged at its `token_uri`, cached until
//!   a minute before it expires), the **metadata server** of a Google VM,
//!   or none (a public bucket).
//! - The endpoint defaults to `https://storage.googleapis.com`; an emulator
//!   names its own.
//! - Idempotent calls are retried on 429 and 5xx with an exponential backoff.
//!
//! Tested against a stand-in HTTP server (mockito); no recorded run against
//! a Google project (maturity rule: a project is outside the lab).

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use reqwest::blocking::{Client, Response};
use stor_ioc::PosixFsFlavor;

use crate::backend::{CountingReader, Storage, StorageError, StorageStats};
use crate::s3::{http_error, read_full, uri_encode, worth_retrying};

/// The default part size of a resumable upload (8 MiB, a multiple of 256 KiB).
pub const GCS_PART: usize = 8 << 20;
/// Resumable upload parts must be multiples of this.
pub const GCS_PART_UNIT: usize = 256 << 10;
/// The OAuth scope a service account asks for.
pub const GCS_SCOPE: &str = "https://www.googleapis.com/auth/devstorage.read_write";
/// The token endpoint of a Google VM's metadata server.
pub const METADATA_TOKEN_URL: &str = "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token";

/// Where the bearer token comes from.
#[derive(Clone)]
pub enum GcsAuth {
    /// An access token the caller resolved.
    Token(String),
    /// A service account key (the JSON file's `client_email`, `private_key`, `token_uri`).
    ServiceAccount { client_email: String, private_key_pem: String, token_uri: String },
    /// The metadata server (a Google VM's attached service account); `url` overrides it.
    MetadataServer { url: String },
    /// No token: a public bucket.
    Anonymous,
}

impl std::fmt::Debug for GcsAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GcsAuth::Token(_) => f.write_str("Token(<redacted>)"),
            GcsAuth::ServiceAccount { client_email, .. } => write!(f, "ServiceAccount({client_email}, <key redacted>)"),
            GcsAuth::MetadataServer { url } => write!(f, "MetadataServer({url})"),
            GcsAuth::Anonymous => f.write_str("Anonymous"),
        }
    }
}

impl GcsAuth {
    /// A service account from its JSON key file's text.
    pub fn from_service_account_json(json: &str) -> Result<Self, StorageError> {
        let v: serde_json::Value = serde_json::from_str(json).map_err(|e| StorageError::Backend(format!("service account key: {e}")))?;
        let field = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string).ok_or_else(|| StorageError::Backend(format!("service account key: no `{k}`")));
        Ok(GcsAuth::ServiceAccount {
            client_email: field("client_email")?,
            private_key_pem: field("private_key")?,
            token_uri: field("token_uri").unwrap_or_else(|_| "https://oauth2.googleapis.com/token".into()),
        })
    }
}

/// Where the bucket is and how to reach it.
#[derive(Debug, Clone)]
pub struct GcsConfig {
    pub bucket: String,
    /// Empty = `https://storage.googleapis.com`.
    pub endpoint: String,
    pub auth: GcsAuth,
}

/// A Google Cloud Storage bucket.
pub struct GcsStorage {
    cfg: GcsConfig,
    base: String,
    client: Client,
    stats: Arc<Mutex<StorageStats>>,
    token: Mutex<Option<(String, Instant)>>,
    part: usize,
    tries: u32,
}

impl GcsStorage {
    pub fn new(cfg: GcsConfig) -> Result<Self, StorageError> {
        let client = crate::web::client()?;
        Self::with_client(cfg, client)
    }

    pub fn with_client(cfg: GcsConfig, client: Client) -> Result<Self, StorageError> {
        if cfg.bucket.is_empty() {
            return Err(StorageError::Backend("gcs: the bucket is required".into()));
        }
        let base = if cfg.endpoint.is_empty() { "https://storage.googleapis.com".to_string() } else { cfg.endpoint.trim_end_matches('/').to_string() };
        let u = url::Url::parse(&base).map_err(|e| StorageError::Backend(format!("gcs endpoint invalid: {e}")))?;
        if !matches!(u.scheme(), "https" | "http") {
            return Err(StorageError::Backend(format!("gcs endpoint must use https or http (got {})", u.scheme())));
        }
        Ok(Self { cfg, base, client, stats: Arc::new(Mutex::new(StorageStats::default())), token: Mutex::new(None), part: GCS_PART, tries: 3 })
    }

    /// Cut resumable uploads into parts of `bytes`, rounded up to 256 KiB
    /// (the tests: `with_part_size_unchecked`).
    pub fn with_part_size(mut self, bytes: usize) -> Self {
        self.part = bytes.max(1).div_ceil(GCS_PART_UNIT) * GCS_PART_UNIT;
        self
    }

    #[cfg(test)]
    fn with_part_size_unchecked(mut self, bytes: usize) -> Self {
        self.part = bytes.max(1);
        self
    }

    fn bump(&self, f: impl FnOnce(&mut StorageStats)) {
        f(&mut self.stats.lock().unwrap_or_else(|p| p.into_inner()));
    }

    fn check_key(key: &str) -> Result<(), StorageError> {
        if key.is_empty() || key.starts_with('/') || key.split('/').any(|c| c == "..") {
            return Err(StorageError::InvalidKey(format!("not an object name: {key:?}")));
        }
        Ok(())
    }

    fn object_url(&self, key: &str) -> String {
        format!("{}/storage/v1/b/{}/o/{}", self.base, uri_encode(&self.cfg.bucket, true), uri_encode(key, true))
    }

    /// The bearer token (cached; refreshed a minute before it expires).
    fn bearer(&self) -> Result<Option<String>, StorageError> {
        match &self.cfg.auth {
            GcsAuth::Anonymous => return Ok(None),
            GcsAuth::Token(t) => return Ok(Some(t.clone())),
            _ => {}
        }
        let mut cache = self.token.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((t, until)) = cache.as_ref() {
            if Instant::now() < *until {
                return Ok(Some(t.clone()));
            }
        }
        let resp = match &self.cfg.auth {
            GcsAuth::ServiceAccount { client_email, private_key_pem, token_uri } => {
                let jwt = service_account_jwt(client_email, private_key_pem, token_uri, chrono::Utc::now().timestamp())?;
                self.client
                    .post(token_uri)
                    .form(&[("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"), ("assertion", jwt.as_str())])
                    .send()
                    .map_err(|e| StorageError::Backend(format!("gcs token {token_uri}: {e}")))?
            }
            GcsAuth::MetadataServer { url } => {
                let url = if url.is_empty() { METADATA_TOKEN_URL } else { url.as_str() };
                self.client.get(url).header("Metadata-Flavor", "Google").send().map_err(|e| StorageError::Backend(format!("gcs metadata token: {e}")))?
            }
            _ => unreachable!("handled above"),
        };
        let resp = ok(resp)?;
        let v: serde_json::Value = resp.text().map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())).map_err(|e| StorageError::Backend(format!("gcs token answer: {e}")))?;
        let tok = v.get("access_token").and_then(|t| t.as_str()).ok_or_else(|| StorageError::Backend("gcs token answer: no access_token".into()))?.to_string();
        let secs = v.get("expires_in").and_then(|e| e.as_u64()).unwrap_or(3600);
        *cache = Some((tok.clone(), Instant::now() + Duration::from_secs(secs.saturating_sub(60))));
        Ok(Some(tok))
    }

    fn send(&self, method: &str, url: &str, query: &[(&str, String)], headers: &[(&str, String)], body: Vec<u8>, idempotent: bool) -> Result<Response, StorageError> {
        let tries = if idempotent { self.tries } else { 1 };
        let mut attempt = 0;
        loop {
            attempt += 1;
            let r = self.send_once(method, url, query, headers, body.clone());
            match r {
                Ok(resp) if attempt >= tries || !worth_retrying(resp.status().as_u16()) => return Ok(resp),
                Err(e) if attempt >= tries => return Err(e),
                _ => std::thread::sleep(Duration::from_millis(100u64 << attempt.min(6))),
            }
        }
    }

    fn send_once(&self, method: &str, url: &str, query: &[(&str, String)], headers: &[(&str, String)], body: Vec<u8>) -> Result<Response, StorageError> {
        let qs: Vec<String> = query.iter().map(|(k, v)| format!("{}={}", uri_encode(k, true), uri_encode(v, true))).collect();
        let full = if qs.is_empty() { url.to_string() } else { format!("{url}?{}", qs.join("&")) };
        let limit = crate::web::limit(body.len());
        let mut req = match method {
            "GET" => self.client.get(&full),
            "POST" => self.client.post(&full).body(body),
            "PUT" => self.client.put(&full).body(body),
            "DELETE" => self.client.delete(&full),
            other => return Err(StorageError::Backend(format!("unsupported method {other}"))),
        };
        if let Some(t) = self.bearer()? {
            req = req.bearer_auth(t);
        }
        for (k, v) in headers {
            req = req.header(*k, v.as_str());
        }
        req.timeout(limit).send().map_err(|e| StorageError::Backend(format!("{method} {url}: {e}")))
    }

    fn upload_media(&self, key: &str, data: Vec<u8>) -> Result<(), StorageError> {
        let url = format!("{}/upload/storage/v1/b/{}/o", self.base, uri_encode(&self.cfg.bucket, true));
        ok(self.send("POST", &url, &[("uploadType", "media".into()), ("name", key.into())], &[("content-type", "application/octet-stream".into())], data, true)?).map(|_| ())
    }

    /// A resumable upload: open the session, send parts with their
    /// `Content-Range`, the last one naming the total.
    fn upload_resumable(&self, key: &str, reader: &mut dyn std::io::Read, mut pending: Vec<u8>) -> Result<u64, StorageError> {
        let url = format!("{}/upload/storage/v1/b/{}/o", self.base, uri_encode(&self.cfg.bucket, true));
        let resp = ok(self.send("POST", &url, &[("uploadType", "resumable".into()), ("name", key.into())], &[("x-upload-content-type", "application/octet-stream".into())], Vec::new(), false)?)?;
        let session = resp
            .headers()
            .get("location")
            .and_then(|l| l.to_str().ok())
            .map(str::to_string)
            .ok_or_else(|| StorageError::Backend(format!("gcs resumable upload {key}: no session URI")))?;
        let mut sent = 0u64;
        loop {
            let mut more = read_full(reader, self.part.saturating_sub(pending.len())).map_err(StorageError::Io)?;
            pending.append(&mut more);
            let chunk = std::mem::take(&mut pending);
            let last = chunk.len() < self.part;
            let n = chunk.len() as u64;
            let range = match (last, n) {
                (true, 0) => format!("bytes */{sent}"),
                (true, _) => format!("bytes {sent}-{}/{}", sent + n - 1, sent + n),
                (false, _) => format!("bytes {sent}-{}/*", sent + n - 1),
            };
            let resp = self.client.put(&session).timeout(crate::web::limit(chunk.len())).header("content-range", range).body(chunk);
            let resp = match self.bearer()? {
                Some(t) => resp.bearer_auth(t),
                None => resp,
            }
            .send()
            .map_err(|e| StorageError::Backend(format!("gcs upload part {key}: {e}")))?;
            let st = resp.status().as_u16();
            sent += n;
            if last {
                ok(resp)?;
                return Ok(sent);
            }
            if st != 308 && !(200..300).contains(&st) {
                return Err(http_error(st, resp));
            }
            // the store says how much it kept; the next part starts behind all
            if let Some(kept) = resp.headers().get("range").and_then(|r| r.to_str().ok()).and_then(|r| r.rsplit_once('-')).and_then(|(_, e)| e.parse::<u64>().ok()) {
                if kept + 1 != sent {
                    return Err(StorageError::Backend(format!("gcs upload {key}: the store kept {} of {sent} byte(s)", kept + 1)));
                }
            }
        }
    }

    fn written(&self, n: u64) -> StorageStats {
        self.bump(|s| {
            s.bytes_written += n;
            s.objects_written += 1;
        });
        StorageStats { bytes_written: n, objects_written: 1, ..Default::default() }
    }

    fn read_resp(&self, resp: Response, key: &str) -> Result<Vec<u8>, StorageError> {
        let b = crate::web::read_body(ok(resp)?).map_err(|e| StorageError::Backend(format!("read {key}: {e}")))?;
        let n = b.len() as u64;
        self.bump(|s| {
            s.bytes_read += n;
            s.objects_read += 1;
        });
        Ok(b)
    }
}

fn ok(resp: Response) -> Result<Response, StorageError> {
    let st = resp.status().as_u16();
    if (200..300).contains(&st) {
        Ok(resp)
    } else {
        Err(http_error(st, resp))
    }
}

/// THE SERVICE ACCOUNT ASSERTION: an RS256 JWT (RFC 7523) for `token_uri`,
/// valid one hour from `now`, signed with the key's PKCS#8 private key.
pub(crate) fn service_account_jwt(email: &str, pem: &str, token_uri: &str, now: i64) -> Result<String, StorageError> {
    let b64 = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
    let header = b64(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = serde_json::json!({ "iss": email, "scope": GCS_SCOPE, "aud": token_uri, "iat": now, "exp": now + 3600 });
    let input = format!("{header}.{}", b64(claims.to_string().as_bytes()));
    let der = pem_body(pem).ok_or_else(|| StorageError::Backend("service account key: private_key is no PEM PRIVATE KEY".into()))?;
    let key = ring::signature::RsaKeyPair::from_pkcs8(&der).map_err(|e| StorageError::Backend(format!("service account key: {e}")))?;
    let mut sig = vec![0u8; key.public().modulus_len()];
    key.sign(&ring::signature::RSA_PKCS1_SHA256, &ring::rand::SystemRandom::new(), input.as_bytes(), &mut sig)
        .map_err(|e| StorageError::Backend(format!("service account key: signing failed: {e}")))?;
    Ok(format!("{input}.{}", b64(&sig)))
}

fn pem_body(pem: &str) -> Option<Vec<u8>> {
    let start = pem.find("-----BEGIN PRIVATE KEY-----")? + "-----BEGIN PRIVATE KEY-----".len();
    let end = pem[start..].find("-----END PRIVATE KEY-----")? + start;
    let text: String = pem[start..end].chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

impl Storage for GcsStorage {
    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError> {
        Self::check_key(key)?;
        if data.len() <= self.part {
            self.upload_media(key, data.to_vec())?;
            return Ok(self.written(data.len() as u64));
        }
        let n = self.upload_resumable(key, &mut &data[..], Vec::new())?;
        Ok(self.written(n))
    }

    fn put_object_stream(&self, key: &str, reader: &mut dyn std::io::Read, _size: Option<u64>) -> Result<StorageStats, StorageError> {
        Self::check_key(key)?;
        let first = read_full(reader, self.part).map_err(StorageError::Io)?;
        if first.len() < self.part {
            let n = first.len() as u64;
            self.upload_media(key, first)?;
            return Ok(self.written(n));
        }
        let n = self.upload_resumable(key, reader, first)?;
        Ok(self.written(n))
    }

    fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        Self::check_key(key)?;
        let resp = self.send("GET", &self.object_url(key), &[("alt", "media".into())], &[], Vec::new(), true)?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        self.read_resp(resp, key).map(Some)
    }

    fn get_object_range(&self, key: &str, offset: u64, len: u64) -> Result<Option<Vec<u8>>, StorageError> {
        Self::check_key(key)?;
        if len == 0 {
            return Ok(Some(Vec::new()));
        }
        let range = format!("bytes={offset}-{}", offset.saturating_add(len - 1));
        let resp = self.send("GET", &self.object_url(key), &[("alt", "media".into())], &[("range", range)], Vec::new(), true)?;
        match resp.status().as_u16() {
            404 => Ok(None),
            416 => Ok(Some(Vec::new())),
            _ => self.read_resp(resp, key).map(Some),
        }
    }

    fn get_object_reader(&self, key: &str) -> Result<Option<Box<dyn std::io::Read + Send>>, StorageError> {
        Self::check_key(key)?;
        let resp = self.send("GET", &self.object_url(key), &[("alt", "media".into())], &[], Vec::new(), true)?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        let resp = ok(resp)?;
        self.bump(|s| s.objects_read += 1);
        Ok(Some(Box::new(CountingReader { inner: resp, stats: self.stats.clone() })))
    }

    fn head_object(&self, key: &str) -> Result<bool, StorageError> {
        Self::check_key(key)?;
        let resp = self.send("GET", &self.object_url(key), &[("fields", "name".into())], &[], Vec::new(), true)?;
        match resp.status().as_u16() {
            404 => Ok(false),
            _ => ok(resp).map(|_| true),
        }
    }

    /// Idempotent like S3: deleting a missing object is `Ok`.
    fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        Self::check_key(key)?;
        let resp = self.send("DELETE", &self.object_url(key), &[], &[], Vec::new(), true)?;
        match resp.status().as_u16() {
            404 => Ok(()),
            _ => ok(resp).map(|_| ()),
        }
    }

    fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let url = format!("{}/storage/v1/b/{}/o", self.base, uri_encode(&self.cfg.bucket, true));
        let mut out = Vec::new();
        let mut page = String::new();
        loop {
            let mut q = vec![("fields", "items(name),nextPageToken".to_string())];
            if !prefix.is_empty() {
                q.push(("prefix", prefix.to_string()));
            }
            if !page.is_empty() {
                q.push(("pageToken", page.clone()));
            }
            let v: serde_json::Value = ok(self.send("GET", &url, &q, &[], Vec::new(), true)?)?.text().map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())).map_err(|e| StorageError::Backend(format!("list {prefix}: {e}")))?;
            if let Some(items) = v.get("items").and_then(|i| i.as_array()) {
                out.extend(items.iter().filter_map(|i| i.get("name").and_then(|n| n.as_str()).map(str::to_string)));
            }
            page = v.get("nextPageToken").and_then(|t| t.as_str()).unwrap_or_default().to_string();
            if page.is_empty() {
                return Ok(out);
            }
        }
    }

    fn flavor(&self) -> PosixFsFlavor {
        PosixFsFlavor::Generic
    }

    fn root_path(&self) -> Option<&Path> {
        None
    }

    fn stats(&self) -> StorageStats {
        *self.stats.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mockito::{Matcher, Server};

    fn store(url: &str, auth: GcsAuth) -> GcsStorage {
        GcsStorage::with_client(GcsConfig { bucket: "bk".into(), endpoint: url.into(), auth }, Client::new()).unwrap()
    }

    #[test]
    fn put_get_head_delete_list_with_a_token() {
        let mut server = Server::new();
        let put = server
            .mock("POST", "/upload/storage/v1/b/bk/o")
            .match_query(Matcher::AllOf(vec![Matcher::UrlEncoded("uploadType".into(), "media".into()), Matcher::UrlEncoded("name".into(), "d/o".into())]))
            .match_header("authorization", "Bearer tok-1")
            .match_body("hello")
            .with_status(200)
            .with_body("{}")
            .create();
        let get = server.mock("GET", "/storage/v1/b/bk/o/d%2Fo").match_query(Matcher::UrlEncoded("alt".into(), "media".into())).with_status(200).with_body("hello").create();
        let range = server.mock("GET", "/storage/v1/b/bk/o/d%2Fr").match_query(Matcher::UrlEncoded("alt".into(), "media".into())).match_header("range", "bytes=1-2").with_status(206).with_body("el").create();
        let head = server.mock("GET", "/storage/v1/b/bk/o/none").match_query(Matcher::Any).with_status(404).create();
        let del = server.mock("DELETE", "/storage/v1/b/bk/o/none").with_status(404).create();
        let list1 = server
            .mock("GET", "/storage/v1/b/bk/o")
            .match_query(Matcher::Regex("^fields=items%28name%29%2CnextPageToken&prefix=d%2F$".into()))
            .with_status(200)
            .with_body(r#"{"items":[{"name":"d/o"}],"nextPageToken":"p2"}"#)
            .create();
        let list2 = server.mock("GET", "/storage/v1/b/bk/o").match_query(Matcher::Regex("pageToken=p2".into())).with_status(200).with_body(r#"{"items":[{"name":"d/z"}]}"#).create();
        let s = store(&server.url(), GcsAuth::Token("tok-1".into()));
        assert_eq!(s.put_object("d/o", b"hello").unwrap().bytes_written, 5);
        assert_eq!(s.get_object_range("d/r", 1, 2).unwrap().as_deref(), Some(&b"el"[..]));
        assert_eq!(s.get_object("d/o").unwrap().as_deref(), Some(&b"hello"[..]));
        assert!(!s.head_object("none").unwrap());
        s.delete_object("none").unwrap();
        assert_eq!(s.list_prefix("d/").unwrap(), ["d/o", "d/z"]);
        for m in [put, range, get, head, del, list1, list2] {
            m.assert();
        }
    }

    #[test]
    fn a_stream_goes_up_as_a_resumable_upload() {
        let mut server = Server::new();
        let session = format!("{}/session/1", server.url());
        let open = server
            .mock("POST", "/upload/storage/v1/b/bk/o")
            .match_query(Matcher::UrlEncoded("uploadType".into(), "resumable".into()))
            .with_status(200)
            .with_header("location", &session)
            .create();
        let p1 = server.mock("PUT", "/session/1").match_header("content-range", "bytes 0-3/*").match_body("0123").with_status(308).create();
        let p2 = server.mock("PUT", "/session/1").match_header("content-range", "bytes 4-7/*").match_body("4567").with_status(308).create();
        let p3 = server.mock("PUT", "/session/1").match_header("content-range", "bytes 8-9/10").match_body("89").with_status(200).with_body("{}").create();
        let s = store(&server.url(), GcsAuth::Anonymous).with_part_size_unchecked(4);
        assert_eq!(s.put_object_stream("big", &mut &b"0123456789"[..], None).unwrap().bytes_written, 10);
        for m in [open, p1, p2, p3] {
            m.assert();
        }
    }

    #[test]
    fn an_exact_multiple_ends_with_an_empty_final_part() {
        let mut server = Server::new();
        let session = format!("{}/session/2", server.url());
        let _open = server.mock("POST", "/upload/storage/v1/b/bk/o").match_query(Matcher::Any).with_status(200).with_header("location", &session).create();
        let _p1 = server.mock("PUT", "/session/2").match_header("content-range", "bytes 0-3/*").with_status(308).create();
        let fin = server.mock("PUT", "/session/2").match_header("content-range", "bytes */4").with_status(200).create();
        let s = store(&server.url(), GcsAuth::Anonymous).with_part_size_unchecked(4);
        assert_eq!(s.put_object_stream("x", &mut &b"0123"[..], Some(4)).unwrap().bytes_written, 4);
        fin.assert();
    }

    #[test]
    fn the_metadata_server_token_is_fetched_once_and_cached() {
        let mut server = Server::new();
        let tok = server
            .mock("GET", "/token")
            .match_header("metadata-flavor", "Google")
            .with_status(200)
            .with_body(r#"{"access_token":"meta-tok","expires_in":3599,"token_type":"Bearer"}"#)
            .expect(1)
            .create();
        let obj = server.mock("GET", "/storage/v1/b/bk/o/k").match_query(Matcher::Any).match_header("authorization", "Bearer meta-tok").with_status(200).with_body("v").expect(2).create();
        let s = store(&server.url(), GcsAuth::MetadataServer { url: format!("{}/token", server.url()) });
        assert!(s.head_object("k").unwrap());
        assert_eq!(s.get_object("k").unwrap().as_deref(), Some(&b"v"[..]));
        tok.assert();
        obj.assert();
    }

    /// An RS256 assertion from a throw-away key (made by openssl at test
    /// time, never stored); skipped where openssl is missing.
    #[test]
    fn a_service_account_signs_an_rs256_assertion_and_trades_it_for_a_token() {
        let dir = std::env::temp_dir().join(format!("ao-gcs-sa-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("k.pem");
        let made = std::process::Command::new("openssl").args(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out"]).arg(&key).output();
        if !made.map(|o| o.status.success()).unwrap_or(false) {
            eprintln!("no openssl — skipped");
            return;
        }
        let pem = std::fs::read_to_string(&key).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let mut server = Server::new();
        let token_uri = format!("{}/oauth2/token", server.url());
        let jwt = service_account_jwt("sa@p.iam.gserviceaccount.com", &pem, &token_uri, 1_800_000_000).unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let claims: serde_json::Value = serde_json::from_slice(&base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["iss"], "sa@p.iam.gserviceaccount.com");
        assert_eq!(claims["aud"], token_uri.as_str());
        assert_eq!(claims["exp"], 1_800_003_600i64);
        assert_eq!(base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(parts[2]).unwrap().len(), 256);

        let json = serde_json::json!({ "client_email": "sa@p.iam.gserviceaccount.com", "private_key": pem, "token_uri": token_uri }).to_string();
        let tok = server
            .mock("POST", "/oauth2/token")
            .match_body(Matcher::Regex("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion=ey".into()))
            .with_status(200)
            .with_body(r#"{"access_token":"sa-tok","expires_in":3600}"#)
            .create();
        let obj = server.mock("GET", "/storage/v1/b/bk/o/k").match_query(Matcher::Any).match_header("authorization", "Bearer sa-tok").with_status(200).create();
        let s = store(&server.url(), GcsAuth::from_service_account_json(&json).unwrap());
        assert!(s.head_object("k").unwrap());
        tok.assert();
        obj.assert();
    }

    #[test]
    fn config_and_keys_are_checked() {
        assert!(GcsStorage::with_client(GcsConfig { bucket: "".into(), endpoint: String::new(), auth: GcsAuth::Anonymous }, Client::new()).is_err());
        assert!(GcsAuth::from_service_account_json("{}").is_err());
        assert!(service_account_jwt("a", "not a pem", "u", 0).is_err());
        assert_eq!(format!("{:?}", GcsAuth::Token("x".into())), "Token(<redacted>)");
        let s = store("", GcsAuth::Anonymous).with_part_size(1);
        assert_eq!(s.part, GCS_PART_UNIT);
        assert!(matches!(s.put_object("/abs", b""), Err(StorageError::InvalidKey(_))));
    }
}
