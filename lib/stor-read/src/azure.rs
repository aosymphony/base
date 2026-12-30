//! NATIVE AZURE BLOB STORAGE — a [`Storage`] over the Blob service REST API.
//!
//! - Objects are block blobs: one `Put Blob` up to the part size, else
//!   `Put Block` per part and one `Put Block List` (streams too: one part in
//!   memory). Reads are `Get Blob` (ranges by `x-ms-range`), existence is
//!   `Get Blob Properties`, listings are `List Blobs` over its markers.
//! - Authorisation, one of: the account's **Shared Key** (HMAC-SHA256 over
//!   the canonical request, service version [`API_VERSION`]), a **SAS token**
//!   appended to every URL, or an **OAuth bearer token** (Microsoft Entra ID).
//!   The secrets are references resolved by the caller (the factory resolves
//!   `env:AZURE_STORAGE_KEY` by default); this module only holds the values.
//! - The endpoint defaults to `https://<account>.blob.core.windows.net`; an
//!   emulator or a sovereign cloud names its own (`http://127.0.0.1:10000/<account>`).
//! - Idempotent calls are retried on 429 and 5xx with an exponential backoff.
//!
//! Tested against a stand-in HTTP server (mockito); no recorded run against
//! an Azure account (maturity rule: an account is outside the lab).

use std::path::Path;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use chrono::Utc;
use hmac::{Hmac, Mac};
use reqwest::blocking::{Client, Response};
use sha2::Sha256;
use stor_ioc::PosixFsFlavor;

use crate::backend::{CountingReader, Storage, StorageError, StorageStats};
use crate::s3::{extract_tag, http_error, read_full, uri_encode, worth_retrying, xml_unescape};

/// The Blob service version this backend speaks.
pub const API_VERSION: &str = "2021-08-06";
/// The part (block) size of a streamed or large write.
pub const AZURE_PART: usize = 8 << 20;

/// How requests are authorised.
#[derive(Clone)]
pub enum AzureAuth {
    /// The storage account key (base64, as the portal shows it).
    SharedKey(String),
    /// A SAS token (`sv=…&sig=…`, with or without the leading `?`).
    Sas(String),
    /// An OAuth 2.0 access token for `https://storage.azure.com/`.
    Bearer(String),
}

impl std::fmt::Debug for AzureAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            AzureAuth::SharedKey(_) => "SharedKey(<redacted>)",
            AzureAuth::Sas(_) => "Sas(<redacted>)",
            AzureAuth::Bearer(_) => "Bearer(<redacted>)",
        })
    }
}

/// Where the container is and how to reach it.
#[derive(Debug, Clone)]
pub struct AzureConfig {
    pub account: String,
    pub container: String,
    /// Empty = `https://<account>.blob.core.windows.net`.
    pub endpoint: String,
    pub auth: AzureAuth,
}

/// A container of an Azure storage account.
pub struct AzureBlobStorage {
    cfg: AzureConfig,
    base: String,
    client: Client,
    stats: Arc<Mutex<StorageStats>>,
    part: usize,
    tries: u32,
}

impl AzureBlobStorage {
    pub fn new(cfg: AzureConfig) -> Result<Self, StorageError> {
        let client = crate::web::client()?;
        Self::with_client(cfg, client)
    }

    pub fn with_client(cfg: AzureConfig, client: Client) -> Result<Self, StorageError> {
        if cfg.account.is_empty() || cfg.container.is_empty() {
            return Err(StorageError::Backend("azure blob: account and container are required".into()));
        }
        if let AzureAuth::SharedKey(k) = &cfg.auth {
            base64::engine::general_purpose::STANDARD.decode(k.trim()).map_err(|_| StorageError::Backend("azure blob: the account key is not base64".into()))?;
        }
        let base = if cfg.endpoint.is_empty() { format!("https://{}.blob.core.windows.net", cfg.account) } else { cfg.endpoint.trim_end_matches('/').to_string() };
        let u = url::Url::parse(&base).map_err(|e| StorageError::Backend(format!("azure blob endpoint invalid: {e}")))?;
        if !matches!(u.scheme(), "https" | "http") {
            return Err(StorageError::Backend(format!("azure blob endpoint must use https or http (got {})", u.scheme())));
        }
        Ok(Self { cfg, base, client, stats: Arc::new(Mutex::new(StorageStats::default())), part: AZURE_PART, tries: 3 })
    }

    /// Cut writes into parts of `bytes` (tests; a gateway with a lower limit).
    pub fn with_part_size(mut self, bytes: usize) -> Self {
        self.part = bytes.max(1);
        self
    }

    fn bump(&self, f: impl FnOnce(&mut StorageStats)) {
        f(&mut self.stats.lock().unwrap_or_else(|p| p.into_inner()));
    }

    fn check_key(key: &str) -> Result<(), StorageError> {
        if key.is_empty() || key.starts_with('/') || key.split('/').any(|c| c == "..") {
            return Err(StorageError::InvalidKey(format!("not a blob name: {key:?}")));
        }
        Ok(())
    }

    fn blob_path(&self, key: &str) -> String {
        format!("/{}/{}", uri_encode(&self.cfg.container, true), uri_encode(key, false))
    }

    /// One request: signed (or SAS / bearer), retried when idempotent.
    fn send(&self, method: &str, path: &str, query: &[(&str, String)], headers: &[(&str, String)], body: Vec<u8>, idempotent: bool) -> Result<Response, StorageError> {
        let tries = if idempotent { self.tries } else { 1 };
        let mut attempt = 0;
        loop {
            attempt += 1;
            let r = self.send_once(method, path, query, headers, body.clone());
            match r {
                Ok(resp) if attempt >= tries || !worth_retrying(resp.status().as_u16()) => return Ok(resp),
                Err(e) if attempt >= tries => return Err(e),
                _ => std::thread::sleep(std::time::Duration::from_millis(100u64 << attempt.min(6))),
            }
        }
    }

    fn send_once(&self, method: &str, path: &str, query: &[(&str, String)], headers: &[(&str, String)], body: Vec<u8>) -> Result<Response, StorageError> {
        let mut q: Vec<(String, String)> = query.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        let mut qs: Vec<String> = q.iter().map(|(k, v)| format!("{}={}", uri_encode(k, true), uri_encode(v, true))).collect();
        if let AzureAuth::Sas(t) = &self.cfg.auth {
            qs.push(t.trim_start_matches('?').to_string());
        }
        let url = if qs.is_empty() { format!("{}{path}", self.base) } else { format!("{}{path}?{}", self.base, qs.join("&")) };
        let mut h: Vec<(String, String)> = vec![("x-ms-date".into(), Utc::now().format("%a, %d %b %Y %H:%M:%S GMT").to_string()), ("x-ms-version".into(), API_VERSION.into())];
        for (k, v) in headers {
            h.push((k.to_ascii_lowercase(), v.clone()));
        }
        match &self.cfg.auth {
            AzureAuth::SharedKey(key) => {
                q.sort();
                let full_path = url::Url::parse(&url).map(|u| u.path().to_string()).unwrap_or_else(|_| path.to_string());
                let sts = string_to_sign(method, body.len(), &h, &self.cfg.account, &full_path, &q);
                h.push(("authorization".into(), format!("SharedKey {}:{}", self.cfg.account, sign(key, &sts)?)));
            }
            AzureAuth::Bearer(t) => h.push(("authorization".into(), format!("Bearer {t}"))),
            AzureAuth::Sas(_) => {}
        }
        let limit = crate::web::limit(body.len());
        let mut req = match method {
            "GET" => self.client.get(&url),
            "HEAD" => self.client.head(&url),
            "PUT" => self.client.put(&url).body(body),
            "DELETE" => self.client.delete(&url),
            other => return Err(StorageError::Backend(format!("unsupported method {other}"))),
        };
        for (k, v) in &h {
            req = req.header(k.as_str(), v.as_str());
        }
        req.timeout(limit).send().map_err(|e| StorageError::Backend(format!("{method} {}{path}: {e}", self.base)))
    }

    fn put_blob(&self, key: &str, data: Vec<u8>) -> Result<(), StorageError> {
        let resp = self.send("PUT", &self.blob_path(key), &[], &[("x-ms-blob-type", "BlockBlob".into())], data, true)?;
        ok(resp).map(|_| ())
    }

    fn put_blocks(&self, key: &str, reader: &mut dyn std::io::Read, mut pending: Vec<u8>) -> Result<u64, StorageError> {
        let path = self.blob_path(key);
        let mut ids = Vec::new();
        let mut total = 0u64;
        loop {
            let mut more = read_full(reader, self.part.saturating_sub(pending.len())).map_err(StorageError::Io)?;
            pending.append(&mut more);
            if pending.is_empty() {
                break;
            }
            let chunk = std::mem::take(&mut pending);
            let last = chunk.len() < self.part;
            total += chunk.len() as u64;
            let id = base64::engine::general_purpose::STANDARD.encode(format!("{:032}", ids.len()));
            let resp = self.send("PUT", &path, &[("comp", "block".into()), ("blockid", id.clone())], &[], chunk, true)?;
            ok(resp)?;
            ids.push(id);
            if last {
                break;
            }
        }
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><BlockList>");
        for id in &ids {
            xml.push_str(&format!("<Latest>{id}</Latest>"));
        }
        xml.push_str("</BlockList>");
        let resp = self.send("PUT", &path, &[("comp", "blocklist".into())], &[], xml.into_bytes(), true)?;
        ok(resp)?;
        Ok(total)
    }

    fn written(&self, n: u64) -> StorageStats {
        self.bump(|s| {
            s.bytes_written += n;
            s.objects_written += 1;
        });
        StorageStats { bytes_written: n, objects_written: 1, ..Default::default() }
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

/// THE SHARED KEY STRING-TO-SIGN (Blob service, version 2015-02-21 and later):
/// the verb, eleven standard headers (Content-Length empty when zero), the
/// canonical `x-ms-` headers, the canonical resource with its query.
pub(crate) fn string_to_sign(method: &str, content_length: usize, headers: &[(String, String)], account: &str, path: &str, query: &[(String, String)]) -> String {
    let get = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).unwrap_or("");
    let len = if content_length == 0 { String::new() } else { content_length.to_string() };
    let mut s = format!(
        "{method}\n{}\n{}\n{len}\n{}\n{}\n\n{}\n{}\n{}\n{}\n{}\n",
        get("content-encoding"),
        get("content-language"),
        get("content-md5"),
        get("content-type"),
        get("if-modified-since"),
        get("if-match"),
        get("if-none-match"),
        get("if-unmodified-since"),
        get("range"),
    );
    let mut ms: Vec<&(String, String)> = headers.iter().filter(|(k, _)| k.starts_with("x-ms-")).collect();
    ms.sort_by(|a, b| a.0.cmp(&b.0));
    for (k, v) in ms {
        s.push_str(&format!("{k}:{}\n", v.trim()));
    }
    s.push_str(&format!("/{account}{path}"));
    let mut q: Vec<(String, String)> = query.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())).collect();
    q.sort();
    let mut i = 0;
    while i < q.len() {
        let name = q[i].0.clone();
        let mut vals = Vec::new();
        while i < q.len() && q[i].0 == name {
            vals.push(q[i].1.clone());
            i += 1;
        }
        s.push_str(&format!("\n{name}:{}", vals.join(",")));
    }
    s
}

pub(crate) fn sign(key_b64: &str, sts: &str) -> Result<String, StorageError> {
    let key = base64::engine::general_purpose::STANDARD.decode(key_b64.trim()).map_err(|_| StorageError::Backend("azure blob: the account key is not base64".into()))?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).map_err(|e| StorageError::Backend(format!("azure blob: {e}")))?;
    mac.update(sts.as_bytes());
    Ok(base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes()))
}

impl Storage for AzureBlobStorage {
    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError> {
        Self::check_key(key)?;
        if data.len() <= self.part {
            self.put_blob(key, data.to_vec())?;
            return Ok(self.written(data.len() as u64));
        }
        let n = self.put_blocks(key, &mut &data[..], Vec::new())?;
        Ok(self.written(n))
    }

    fn put_object_stream(&self, key: &str, reader: &mut dyn std::io::Read, _size: Option<u64>) -> Result<StorageStats, StorageError> {
        Self::check_key(key)?;
        let first = read_full(reader, self.part).map_err(StorageError::Io)?;
        if first.len() < self.part {
            let n = first.len() as u64;
            self.put_blob(key, first)?;
            return Ok(self.written(n));
        }
        let n = self.put_blocks(key, reader, first)?;
        Ok(self.written(n))
    }

    fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        Self::check_key(key)?;
        let resp = self.send("GET", &self.blob_path(key), &[], &[], Vec::new(), true)?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        let b = crate::web::read_body(ok(resp)?).map_err(|e| StorageError::Backend(format!("read {key}: {e}")))?;
        let n = b.len() as u64;
        self.bump(|s| {
            s.bytes_read += n;
            s.objects_read += 1;
        });
        Ok(Some(b))
    }

    fn get_object_range(&self, key: &str, offset: u64, len: u64) -> Result<Option<Vec<u8>>, StorageError> {
        Self::check_key(key)?;
        if len == 0 {
            return Ok(Some(Vec::new()));
        }
        let range = format!("bytes={offset}-{}", offset.saturating_add(len - 1));
        let resp = self.send("GET", &self.blob_path(key), &[], &[("x-ms-range", range)], Vec::new(), true)?;
        match resp.status().as_u16() {
            404 => return Ok(None),
            416 => return Ok(Some(Vec::new())),
            _ => {}
        }
        let b = crate::web::read_body(ok(resp)?).map_err(|e| StorageError::Backend(format!("read {key}: {e}")))?;
        let n = b.len() as u64;
        self.bump(|s| {
            s.bytes_read += n;
            s.objects_read += 1;
        });
        Ok(Some(b))
    }

    fn get_object_reader(&self, key: &str) -> Result<Option<Box<dyn std::io::Read + Send>>, StorageError> {
        Self::check_key(key)?;
        let resp = self.send("GET", &self.blob_path(key), &[], &[], Vec::new(), true)?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        let resp = ok(resp)?;
        self.bump(|s| s.objects_read += 1);
        Ok(Some(Box::new(CountingReader { inner: resp, stats: self.stats.clone() })))
    }

    fn head_object(&self, key: &str) -> Result<bool, StorageError> {
        Self::check_key(key)?;
        let resp = self.send("HEAD", &self.blob_path(key), &[], &[], Vec::new(), true)?;
        match resp.status().as_u16() {
            404 => Ok(false),
            _ => ok(resp).map(|_| true),
        }
    }

    /// Idempotent like S3: deleting a missing blob is `Ok`.
    fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        Self::check_key(key)?;
        let resp = self.send("DELETE", &self.blob_path(key), &[], &[], Vec::new(), true)?;
        match resp.status().as_u16() {
            404 => Ok(()),
            _ => ok(resp).map(|_| ()),
        }
    }

    fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let path = format!("/{}", uri_encode(&self.cfg.container, true));
        let mut out = Vec::new();
        let mut marker = String::new();
        loop {
            let mut q = vec![("restype", "container".to_string()), ("comp", "list".to_string())];
            if !prefix.is_empty() {
                q.push(("prefix", prefix.to_string()));
            }
            if !marker.is_empty() {
                q.push(("marker", marker.clone()));
            }
            let body = ok(self.send("GET", &path, &q, &[], Vec::new(), true)?)?.text().map_err(|e| StorageError::Backend(format!("list {prefix}: {e}")))?;
            let mut rest = body.as_str();
            while let Some(i) = rest.find("<Blob>") {
                let blob = &rest[i..];
                let end = blob.find("</Blob>").map(|e| e + 7).unwrap_or(blob.len());
                if let Some(n) = extract_tag(&blob[..end], "Name") {
                    out.push(xml_unescape(&n));
                }
                rest = &blob[end..];
            }
            marker = extract_tag(&body, "NextMarker").map(|m| xml_unescape(&m)).unwrap_or_default();
            if marker.is_empty() {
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

    const KEY: &str = "ZGV2c3RvcmVhY2NvdW50MWtleQ=="; // base64("devstoreaccount1key")

    fn store(url: &str, auth: AzureAuth) -> AzureBlobStorage {
        AzureBlobStorage::with_client(AzureConfig { account: "acct".into(), container: "c".into(), endpoint: url.into(), auth }, Client::new()).unwrap()
    }

    #[test]
    fn the_string_to_sign_follows_the_shared_key_layout() {
        let h = vec![("x-ms-version".to_string(), API_VERSION.to_string()), ("x-ms-date".to_string(), "Mon, 01 Jan 2026 00:00:00 GMT".to_string()), ("x-ms-blob-type".to_string(), "BlockBlob".to_string())];
        let q = vec![("comp".to_string(), "block".to_string()), ("blockid".to_string(), "AA==".to_string())];
        let s = string_to_sign("PUT", 5, &h, "acct", "/c/a%20b", &q);
        let want = "PUT\n\n\n5\n\n\n\n\n\n\n\n\nx-ms-blob-type:BlockBlob\nx-ms-date:Mon, 01 Jan 2026 00:00:00 GMT\nx-ms-version:2021-08-06\n/acct/c/a%20b\nblockid:AA==\ncomp:block";
        assert_eq!(s, want);
        // zero length is an empty line, not "0"
        assert!(string_to_sign("GET", 0, &h, "acct", "/c/x", &[]).starts_with("GET\n\n\n\n"));
        // the signature is HMAC-SHA256 under the decoded key
        let mut mac = Hmac::<Sha256>::new_from_slice(b"devstoreaccount1key").unwrap();
        mac.update(want.as_bytes());
        assert_eq!(sign(KEY, want).unwrap(), base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes()));
    }

    #[test]
    fn put_get_head_delete_with_shared_key() {
        let mut server = Server::new();
        let put = server
            .mock("PUT", "/c/dir/obj")
            .match_header("x-ms-blob-type", "BlockBlob")
            .match_header("x-ms-version", API_VERSION)
            .match_header("authorization", Matcher::Regex("^SharedKey acct:[A-Za-z0-9+/=]{44}$".into()))
            .match_body("hello")
            .with_status(201)
            .create();
        let get = server.mock("GET", "/c/dir/obj").with_status(200).with_body("hello").create();
        let head = server.mock("HEAD", "/c/dir/obj").with_status(200).create();
        let gone = server.mock("HEAD", "/c/none").with_status(404).create();
        let del = server.mock("DELETE", "/c/none").with_status(404).create();
        let s = store(&server.url(), AzureAuth::SharedKey(KEY.into()));
        assert_eq!(s.put_object("dir/obj", b"hello").unwrap().bytes_written, 5);
        assert_eq!(s.get_object("dir/obj").unwrap().as_deref(), Some(&b"hello"[..]));
        assert!(s.head_object("dir/obj").unwrap());
        assert!(!s.head_object("none").unwrap());
        s.delete_object("none").unwrap();
        for m in [put, get, head, gone, del] {
            m.assert();
        }
    }

    #[test]
    fn a_large_or_streamed_write_goes_in_blocks() {
        let mut server = Server::new();
        let blocks = server.mock("PUT", "/c/big").match_query(Matcher::UrlEncoded("comp".into(), "block".into())).with_status(201).expect(3).create();
        let list = server
            .mock("PUT", "/c/big")
            .match_query(Matcher::UrlEncoded("comp".into(), "blocklist".into()))
            .match_body(Matcher::Regex("^<\\?xml.*<BlockList>(<Latest>[A-Za-z0-9+/=]+</Latest>){3}</BlockList>$".into()))
            .with_status(201)
            .create();
        let s = store(&server.url(), AzureAuth::Bearer("tok".into())).with_part_size(4);
        let st = s.put_object_stream("big", &mut &b"0123456789"[..], None).unwrap();
        assert_eq!(st.bytes_written, 10);
        blocks.assert();
        list.assert();
    }

    #[test]
    fn sas_rides_on_the_url_and_listing_follows_markers() {
        let mut server = Server::new();
        let p1 = server
            .mock("GET", "/c")
            .match_query(Matcher::Regex("^restype=container&comp=list&prefix=p%2F&sv=2021&sig=abc$".into()))
            .with_status(200)
            .with_body("<EnumerationResults><Blobs><Blob><Name>p/a</Name></Blob><Blob><Name>p/b&amp;c</Name></Blob></Blobs><NextMarker>m2</NextMarker></EnumerationResults>")
            .create();
        let p2 = server
            .mock("GET", "/c")
            .match_query(Matcher::Regex("^restype=container&comp=list&prefix=p%2F&marker=m2&sv=2021&sig=abc$".into()))
            .with_status(200)
            .with_body("<EnumerationResults><Blobs><Blob><Name>p/z</Name></Blob></Blobs><NextMarker/></EnumerationResults>")
            .create();
        let s = store(&server.url(), AzureAuth::Sas("?sv=2021&sig=abc".into()));
        assert_eq!(s.list_prefix("p/").unwrap(), ["p/a", "p/b&c", "p/z"]);
        p1.assert();
        p2.assert();
    }

    #[test]
    fn ranges_and_retries() {
        let mut server = Server::new();
        let r = server.mock("GET", "/c/k").match_header("x-ms-range", "bytes=2-4").with_status(206).with_body("234").create();
        let busy = server.mock("GET", "/c/busy").with_status(503).expect(3).create();
        let s = store(&server.url(), AzureAuth::Bearer("t".into()));
        assert_eq!(s.get_object_range("k", 2, 3).unwrap().as_deref(), Some(&b"234"[..]));
        assert!(s.get_object("busy").is_err());
        r.assert();
        busy.assert();
    }

    #[test]
    fn config_is_checked_and_secrets_never_shown() {
        assert!(AzureBlobStorage::with_client(AzureConfig { account: "a".into(), container: "".into(), endpoint: String::new(), auth: AzureAuth::Bearer("t".into()) }, Client::new()).is_err());
        assert!(AzureBlobStorage::with_client(AzureConfig { account: "a".into(), container: "c".into(), endpoint: String::new(), auth: AzureAuth::SharedKey("not base64!".into()) }, Client::new()).is_err());
        assert_eq!(format!("{:?}", AzureAuth::SharedKey(KEY.into())), "SharedKey(<redacted>)");
        let s = AzureBlobStorage::with_client(AzureConfig { account: "acct".into(), container: "c".into(), endpoint: String::new(), auth: AzureAuth::Bearer("t".into()) }, Client::new()).unwrap();
        assert_eq!(s.base, "https://acct.blob.core.windows.net");
        assert!(matches!(s.put_object("../x", b""), Err(StorageError::InvalidKey(_))));
    }
}
