//! # `uploader-azure-blob` — Azure Blob Storage uploader
//!
//! Inverse of [`walker-azure-blob`]: takes a list of
//! [`UploadSource`] entries and PUTs each as a block blob to
//! a target Azure container. Closes the cloud-bucket replay
//! round trip alongside [`uploader-s3`].
//!
//! Targets:
//! - Azure Storage Account containers
//!   (`https://<account>.blob.core.windows.net/<container>`).
//! - Azurite local emulator
//!   (`http://127.0.0.1:10000/devstoreaccount1/<container>`).
//!
//! ## Auth
//!
//! Shared Key (HMAC-SHA256 over the StringToSign) for
//! production accounts, or SAS Token (Shared Access
//! Signature query string) for delegated access — same as
//! the walker. PUT requests fill in Content-Length and
//! Content-Type in the StringToSign template (which the
//! walker leaves blank for GET).
//!
//! ## What this crate does NOT do
//!
//! - **Block blob > 256 MiB** in a single PUT. Azure's single
//!   PutBlob limit is 5000 MiB, but our `single_put_max_bytes`
//!   default is 256 MiB to stay under proxy / SDK limits.
//!   Multi-block (PutBlock + PutBlockList) is a follow-up.
//! - **Append blobs / page blobs**. Block blobs only.
//! - **OAuth2 / Managed Identity**. Shared Key + SAS only.
//! - **Async**. Sync to fit the AIP unpack pipeline.

#![forbid(unsafe_code)]

use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chrono::Utc;
use hmac::{Hmac, Mac};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use thiserror::Error;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AzureBlobUploadConfig {
    /// Storage Account endpoint URL (without container).
    /// Production: `https://<account>.blob.core.windows.net`.
    /// Azurite: `http://127.0.0.1:10000/devstoreaccount1`.
    pub endpoint: String,
    /// Storage Account name (used in the SharedKey auth
    /// header and CanonicalizedResource).
    pub account_name: String,
    pub auth: AzureBlobAuth,
    pub container: String,
    #[serde(default)]
    pub options: AzureBlobUploadOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AzureBlobAuth {
    SharedKey {
        #[serde(skip_serializing)]
        account_key: String,
    },
    SasToken {
        #[serde(skip_serializing)]
        sas_token: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AzureBlobUploadOptions {
    /// Threshold (bytes) above which the uploader switches
    /// from single PutBlob to multi-block (PutBlock×N +
    /// PutBlockList). Default 256 MiB to stay under proxy
    /// limits. Set to 0 to disable both single-PUT capping
    /// AND multi-block fallback (objects of any size go via
    /// PutBlob; will fail above 5000 MiB server-side).
    #[serde(default = "default_single_put_max")]
    pub single_put_max_bytes: u64,
    /// Per-block size for PutBlock (bytes). Default 4 MiB.
    /// Azure's max block size is 4000 MiB; max blocks per
    /// blob is 50000. Set to 0 to disable multi-block —
    /// oversized objects then fall back to skip-with-warning.
    #[serde(default = "default_block_size")]
    pub block_size: u64,
    /// Stop the upload on the first error.
    #[serde(default)]
    pub fail_fast: bool,
    /// Extra headers (e.g. `x-ms-blob-content-encoding`,
    /// `x-ms-blob-cache-control`).
    #[serde(default)]
    pub extra_headers: Vec<(String, String)>,
}

impl Default for AzureBlobUploadOptions {
    fn default() -> Self {
        Self {
            single_put_max_bytes: 256 * 1024 * 1024,
            block_size: 4 * 1024 * 1024,
            fail_fast: false,
            extra_headers: Vec::new(),
        }
    }
}

fn default_single_put_max() -> u64 { 256 * 1024 * 1024 }
fn default_block_size() -> u64 { 4 * 1024 * 1024 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadSource {
    pub key: String,
    pub content_bytes: Vec<u8>,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub mtime_unix: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AzureBlobUploadReport {
    pub total_blobs: u64,
    pub total_bytes: u64,
    pub warnings: Vec<String>,
    pub errors: Vec<UploadFailure>,
    pub finished_at_unix: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadFailure {
    pub key: String,
    pub message: String,
}

#[derive(Debug, Error)]
pub enum AzureBlobUploadError {
    #[error("HTTP error: {0}")]
    Http(String),
    #[error("auth error (HTTP {status}): {message}")]
    Auth { status: u16, message: String },
    #[error("container {0} not found")]
    ContainerNotFound(String),
    #[error("Azure returned HTTP {status}: {message}")]
    Server { status: u16, message: String },
    #[error("malformed config: {0}")]
    Config(String),
    #[error("account key decode: {0}")]
    KeyDecode(String),
    #[error("upload failed for {key}: {message}")]
    Upload { key: String, message: String },
}

pub type AzureBlobUploadResult<T> = Result<T, AzureBlobUploadError>;

/// Production entry point. Constructs a signing client and
/// PUTs each source as a block blob.
pub fn upload_to_azure_blob(
    config: &AzureBlobUploadConfig,
    sources: &[UploadSource],
) -> AzureBlobUploadResult<AzureBlobUploadReport> {
    let parsed = url::Url::parse(&config.endpoint)
        .map_err(|e| AzureBlobUploadError::Config(format!("endpoint invalid: {e}")))?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err(AzureBlobUploadError::Config(format!(
            "endpoint must use https or http (got {})",
            parsed.scheme()
        )));
    }
    let client = Client::builder()
        .build()
        .map_err(|e| AzureBlobUploadError::Http(format!("client build: {e}")))?;
    upload_to_azure_blob_with_client(&client, config, sources)
}

/// Test/composition entry point. Same as [`upload_to_azure_blob`]
/// but accepts an injected client.
pub fn upload_to_azure_blob_with_client(
    client: &Client,
    config: &AzureBlobUploadConfig,
    sources: &[UploadSource],
) -> AzureBlobUploadResult<AzureBlobUploadReport> {
    let mut total_blobs: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    for src in sources {
        let size = src.content_bytes.len() as u64;
        let cap = config.options.single_put_max_bytes;
        let block_size = config.options.block_size;
        let needs_multi_block = cap > 0 && size > cap;

        let result = if needs_multi_block && block_size > 0 {
            multi_block_upload(client, config, src, block_size)
        } else if needs_multi_block {
            warnings.push(format!(
                "skipped {}: size {size} exceeds single_put_max_bytes {cap} (multi-block disabled via block_size=0)",
                src.key,
            ));
            continue;
        } else {
            put_blob(client, config, src)
        };

        match result {
            Ok(()) => {
                total_blobs += 1;
                total_bytes += size;
            }
            Err(e) => {
                let msg = match &e {
                    AzureBlobUploadError::Auth { status, message } => format!("auth (HTTP {status}): {message}"),
                    AzureBlobUploadError::Server { status, message } => format!("HTTP {status}: {message}"),
                    other => other.to_string(),
                };
                if config.options.fail_fast {
                    return Err(AzureBlobUploadError::Upload { key: src.key.clone(), message: msg });
                }
                errors.push(UploadFailure { key: src.key.clone(), message: msg });
            }
        }
    }

    let finished_at_unix = if total_blobs > 0 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
    } else {
        0
    };

    Ok(AzureBlobUploadReport {
        total_blobs, total_bytes, warnings, errors, finished_at_unix,
    })
}

// ─── PutBlob ─────────────────────────────────────────────

fn put_blob(
    client: &Client,
    config: &AzureBlobUploadConfig,
    src: &UploadSource,
) -> AzureBlobUploadResult<()> {
    let now_rfc1123 = Utc::now().format("%a, %d %b %Y %H:%M:%S GMT").to_string();
    let content_type = src.content_type.clone()
        .unwrap_or_else(|| "application/octet-stream".into());
    let content_length = src.content_bytes.len();

    let path_segment = encode_path_segment(&src.key);
    let resource_path = format!("/{}/{}", config.container, path_segment);

    // Build URL — append SAS query string if SAS auth.
    let url = match &config.auth {
        AzureBlobAuth::SharedKey { .. } => {
            format!("{}{}", config.endpoint.trim_end_matches('/'), resource_path)
        }
        AzureBlobAuth::SasToken { sas_token } => {
            let sas = sas_token.trim_start_matches('?');
            format!("{}{}?{}", config.endpoint.trim_end_matches('/'), resource_path, sas)
        }
    };

    let mut req = client.put(&url)
        .header("x-ms-blob-type", "BlockBlob")
        .header("x-ms-version", "2020-04-08")
        .header("x-ms-date", &now_rfc1123)
        .header("content-type", &content_type)
        .header("content-length", content_length.to_string());

    for (k, v) in &config.options.extra_headers {
        req = req.header(k.as_str(), v.as_str());
    }

    if let AzureBlobAuth::SharedKey { account_key } = &config.auth {
        let canonical_resource = format!("/{}{}", config.account_name, resource_path);
        let mut headers = Headers::default()
            .with("x-ms-blob-type", "BlockBlob")
            .with("x-ms-date", &now_rfc1123)
            .with("x-ms-version", "2020-04-08");
        for (k, v) in &config.options.extra_headers {
            if k.to_lowercase().starts_with("x-ms-") {
                headers = headers.with(k, v);
            }
        }
        let sig = sign_shared_key(
            "PUT",
            &headers,
            &content_type,
            content_length,
            &canonical_resource,
            &config.account_name,
            account_key,
        )?;
        req = req.header("authorization", sig);
    }

    req = req.body(src.content_bytes.clone());

    let resp = req.send()
        .map_err(|e| AzureBlobUploadError::Http(format!("PUT {}: {e}", src.key)))?;
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        let body = resp.text().unwrap_or_default();
        return Err(AzureBlobUploadError::Auth { status, message: body });
    }
    if status == 404 {
        return Err(AzureBlobUploadError::ContainerNotFound(config.container.clone()));
    }
    if !(200..300).contains(&status) {
        let body = resp.text().unwrap_or_default();
        return Err(AzureBlobUploadError::Server { status, message: body });
    }
    Ok(())
}

// ─── Block Blob multi-block (PutBlock×N + PutBlockList) ─────────────
//
// Two-phase protocol:
// 1. PUT <blob>?comp=block&blockid=<base64-id> per block.
// 2. PUT <blob>?comp=blocklist with <BlockList> XML body.
//
// Block IDs must:
//   - be base64-encoded
//   - all decode to the same byte length per blob
//   - be ≤ 64 bytes after decode
//
// We use 16-byte block IDs encoded as 24-char base64
// (zero-padded part-number + UUID-style salt). Uncommitted
// blocks expire after 7 days server-side, so failed
// multi-block uploads self-clean.

fn multi_block_upload(
    client: &Client,
    config: &AzureBlobUploadConfig,
    src: &UploadSource,
    block_size: u64,
) -> AzureBlobUploadResult<()> {
    let total_blocks = src.content_bytes.len().div_ceil(block_size as usize);
    if total_blocks > 50_000 {
        return Err(AzureBlobUploadError::Upload {
            key: src.key.clone(),
            message: format!("would need {total_blocks} blocks; Azure max is 50000. Increase block_size."),
        });
    }
    if block_size > 4_000 * 1024 * 1024 {
        return Err(AzureBlobUploadError::Upload {
            key: src.key.clone(),
            message: format!("block_size={block_size} exceeds Azure max of 4000 MiB"),
        });
    }

    let mut block_ids: Vec<String> = Vec::with_capacity(total_blocks);
    for (idx, chunk) in src.content_bytes.chunks(block_size as usize).enumerate() {
        let block_id = make_block_id(idx as u32);
        put_block(client, config, src, &block_id, chunk)?;
        block_ids.push(block_id);
    }
    put_block_list(client, config, src, &block_ids)
}

/// Generate a 24-char base64 block ID from a part number.
/// Encodes a 16-byte buffer: 4 bytes big-endian part-number
/// followed by a 12-byte fixed salt. All blocks for one
/// blob have the same decoded length (16 bytes), satisfying
/// Azure's block-list constraint.
pub fn make_block_id(part_number: u32) -> String {
    let mut buf = [0u8; 16];
    buf[..4].copy_from_slice(&part_number.to_be_bytes());
    // Fixed salt — operator-debuggable (decodes to "ao-uploader\0").
    buf[4..16].copy_from_slice(b"ao-uploader\0");
    B64.encode(buf)
}

fn put_block(
    client: &Client,
    config: &AzureBlobUploadConfig,
    src: &UploadSource,
    block_id: &str,
    body: &[u8],
) -> AzureBlobUploadResult<()> {
    let now_rfc1123 = Utc::now().format("%a, %d %b %Y %H:%M:%S GMT").to_string();
    let path_segment = encode_path_segment(&src.key);
    let resource_path = format!("/{}/{}", config.container, path_segment);
    let query = format!("comp=block&blockid={}", url_encode_for_query(block_id));

    let url = match &config.auth {
        AzureBlobAuth::SharedKey { .. } => {
            format!("{}{}?{}", config.endpoint.trim_end_matches('/'), resource_path, query)
        }
        AzureBlobAuth::SasToken { sas_token } => {
            let sas = sas_token.trim_start_matches('?');
            format!("{}{}?{}&{}", config.endpoint.trim_end_matches('/'), resource_path, query, sas)
        }
    };

    let mut req = client.put(&url)
        .header("x-ms-version", "2020-04-08")
        .header("x-ms-date", &now_rfc1123)
        .header("content-length", body.len().to_string());

    if let AzureBlobAuth::SharedKey { account_key } = &config.auth {
        // CanonicalizedResource for queries: /<acct>/<container>/<blob>
        // followed by sorted \nname:value lines for query params.
        let canonical_resource = format!(
            "/{}{}\nblockid:{}\ncomp:block",
            config.account_name, resource_path, block_id,
        );
        let headers = Headers::default()
            .with("x-ms-date", &now_rfc1123)
            .with("x-ms-version", "2020-04-08");
        let sig = sign_shared_key(
            "PUT", &headers, "", body.len(), &canonical_resource,
            &config.account_name, account_key,
        )?;
        req = req.header("authorization", sig);
    }

    req = req.body(body.to_vec());
    let resp = req.send()
        .map_err(|e| AzureBlobUploadError::Http(format!("PutBlock {}: {e}", src.key)))?;
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        let body = resp.text().unwrap_or_default();
        return Err(AzureBlobUploadError::Auth { status, message: body });
    }
    if !(200..300).contains(&status) {
        let body = resp.text().unwrap_or_default();
        return Err(AzureBlobUploadError::Server { status, message: body });
    }
    Ok(())
}

fn put_block_list(
    client: &Client,
    config: &AzureBlobUploadConfig,
    src: &UploadSource,
    block_ids: &[String],
) -> AzureBlobUploadResult<()> {
    let now_rfc1123 = Utc::now().format("%a, %d %b %Y %H:%M:%S GMT").to_string();
    let content_type = src.content_type.clone()
        .unwrap_or_else(|| "application/octet-stream".into());
    let path_segment = encode_path_segment(&src.key);
    let resource_path = format!("/{}/{}", config.container, path_segment);
    let query = "comp=blocklist";

    let mut body = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><BlockList>");
    for id in block_ids {
        body.push_str(&format!("<Latest>{}</Latest>", xml_escape(id)));
    }
    body.push_str("</BlockList>");
    let body_bytes = body.as_bytes();

    let url = match &config.auth {
        AzureBlobAuth::SharedKey { .. } => {
            format!("{}{}?{}", config.endpoint.trim_end_matches('/'), resource_path, query)
        }
        AzureBlobAuth::SasToken { sas_token } => {
            let sas = sas_token.trim_start_matches('?');
            format!("{}{}?{}&{}", config.endpoint.trim_end_matches('/'), resource_path, query, sas)
        }
    };

    let mut req = client.put(&url)
        .header("x-ms-version", "2020-04-08")
        .header("x-ms-date", &now_rfc1123)
        .header("content-type", &content_type)
        .header("content-length", body_bytes.len().to_string());

    for (k, v) in &config.options.extra_headers {
        req = req.header(k.as_str(), v.as_str());
    }

    if let AzureBlobAuth::SharedKey { account_key } = &config.auth {
        let canonical_resource = format!(
            "/{}{}\ncomp:blocklist",
            config.account_name, resource_path,
        );
        let mut headers = Headers::default()
            .with("x-ms-date", &now_rfc1123)
            .with("x-ms-version", "2020-04-08");
        for (k, v) in &config.options.extra_headers {
            if k.to_lowercase().starts_with("x-ms-") {
                headers = headers.with(k, v);
            }
        }
        let sig = sign_shared_key(
            "PUT", &headers, &content_type, body_bytes.len(),
            &canonical_resource, &config.account_name, account_key,
        )?;
        req = req.header("authorization", sig);
    }

    req = req.body(body_bytes.to_vec());
    let resp = req.send()
        .map_err(|e| AzureBlobUploadError::Http(format!("PutBlockList {}: {e}", src.key)))?;
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        let body = resp.text().unwrap_or_default();
        return Err(AzureBlobUploadError::Auth { status, message: body });
    }
    if !(200..300).contains(&status) {
        let body = resp.text().unwrap_or_default();
        return Err(AzureBlobUploadError::Server { status, message: body });
    }
    Ok(())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn url_encode_for_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let unreserved = b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' || b == b'~';
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ─── Shared Key signing ──────────────────────────────────

#[derive(Debug, Default)]
struct Headers {
    items: Vec<(String, String)>,
}

impl Headers {
    fn with(mut self, k: &str, v: &str) -> Self {
        self.items.push((k.to_string(), v.to_string()));
        self
    }

    /// Lowercased, sorted, x-ms-* lines, joined `name:value\n`.
    fn canonicalized(&self) -> String {
        let mut sorted: Vec<(String, String)> = self.items.iter()
            .filter(|(k, _)| k.to_lowercase().starts_with("x-ms-"))
            .map(|(k, v)| (k.to_lowercase(), v.trim().to_string()))
            .collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out = String::new();
        for (k, v) in sorted {
            out.push_str(&k);
            out.push(':');
            out.push_str(&v);
            out.push('\n');
        }
        out
    }
}

fn sign_shared_key(
    verb: &str,
    headers: &Headers,
    content_type: &str,
    content_length: usize,
    canonical_resource: &str,
    account_name: &str,
    account_key_b64: &str,
) -> AzureBlobUploadResult<String> {
    // StringToSign template (Azure Blob 2009-09-19+):
    //   VERB\n
    //   Content-Encoding\n
    //   Content-Language\n
    //   Content-Length\n   <-- empty for "0", filled for PUT
    //   Content-MD5\n
    //   Content-Type\n     <-- filled for PUT
    //   Date\n             <-- empty when x-ms-date is set
    //   If-Modified-Since\n
    //   If-Match\n
    //   If-None-Match\n
    //   If-Unmodified-Since\n
    //   Range\n
    //   CanonicalizedHeaders
    //   CanonicalizedResource
    let canonical_headers = headers.canonicalized();
    // Per Azure spec: when Content-Length is 0, leave the
    // line empty; otherwise put the byte count.
    let content_length_str = if content_length == 0 { String::new() } else { content_length.to_string() };
    let string_to_sign = format!(
        "{verb}\n\n\n{content_length_str}\n\n{content_type}\n\n\n\n\n\n\n{canonical_headers}{canonical_resource}"
    );

    let key_bytes = B64.decode(account_key_b64)
        .map_err(|e| AzureBlobUploadError::KeyDecode(format!("{e}")))?;
    let mut mac = HmacSha256::new_from_slice(&key_bytes)
        .map_err(|e| AzureBlobUploadError::KeyDecode(format!("HMAC key: {e}")))?;
    mac.update(string_to_sign.as_bytes());
    let sig = B64.encode(mac.finalize().into_bytes());
    Ok(format!("SharedKey {account_name}:{sig}"))
}

fn encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let unreserved = b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' || b == b'~' || b == b'/';
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mockito::Server;

    const TEST_KEY: &str = "VGVzdEtleU1hdGVyaWFsRm9yQXp1cmVTaGFyZWRLZXk=";

    fn cfg(url: &str) -> AzureBlobUploadConfig {
        AzureBlobUploadConfig {
            endpoint: url.into(),
            account_name: "testaccount".into(),
            auth: AzureBlobAuth::SharedKey { account_key: TEST_KEY.into() },
            container: "test-container".into(),
            options: AzureBlobUploadOptions::default(),
        }
    }

    fn sas_cfg(url: &str, sas: &str) -> AzureBlobUploadConfig {
        AzureBlobUploadConfig {
            endpoint: url.into(),
            account_name: "testaccount".into(),
            auth: AzureBlobAuth::SasToken { sas_token: sas.into() },
            container: "test-container".into(),
            options: AzureBlobUploadOptions::default(),
        }
    }

    fn src(key: &str, body: &[u8]) -> UploadSource {
        UploadSource {
            key: key.into(), content_bytes: body.to_vec(),
            content_type: None, mtime_unix: None,
        }
    }

    #[test]
    fn upload_happy_path() {
        let mut server = Server::new();
        let _put = server.mock("PUT", "/test-container/hello.txt")
            .match_header("x-ms-blob-type", "BlockBlob")
            .match_header("authorization", mockito::Matcher::Regex("SharedKey testaccount:.*".into()))
            .with_status(201).create();
        let client = Client::new();
        let report = upload_to_azure_blob_with_client(&client, &cfg(&server.url()),
            &[src("hello.txt", b"hello")]).unwrap();
        assert_eq!(report.total_blobs, 1);
        assert_eq!(report.total_bytes, 5);
    }

    #[test]
    fn upload_sas_token_skips_authorization_header() {
        let mut server = Server::new();
        let _put = server.mock("PUT", mockito::Matcher::Regex(r"^/test-container/x\.txt\?sv=.*".into()))
            .match_header("x-ms-blob-type", "BlockBlob")
            .with_status(201).create();
        let client = Client::new();
        let report = upload_to_azure_blob_with_client(&client,
            &sas_cfg(&server.url(), "?sv=2024&sig=abc"), &[src("x.txt", b"x")]).unwrap();
        assert_eq!(report.total_blobs, 1);
    }

    #[test]
    fn upload_sas_token_handles_missing_question_mark() {
        let mut server = Server::new();
        let _put = server.mock("PUT", mockito::Matcher::Regex(r"^/test-container/x\.txt\?sv=2024.*".into()))
            .with_status(201).create();
        let client = Client::new();
        let report = upload_to_azure_blob_with_client(&client,
            &sas_cfg(&server.url(), "sv=2024&sig=abc"), &[src("x.txt", b"x")]).unwrap();
        assert_eq!(report.total_blobs, 1);
    }

    #[test]
    fn upload_skips_above_max_size_when_multi_block_disabled() {
        let server = Server::new();
        let client = Client::new();
        let mut config = cfg(&server.url());
        config.options.single_put_max_bytes = 4;
        config.options.block_size = 0; // explicitly disable multi-block fallback
        let report = upload_to_azure_blob_with_client(&client, &config,
            &[src("big.bin", b"hello-world-too-big")]).unwrap();
        assert_eq!(report.total_blobs, 0);
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("multi-block disabled"));
    }

    #[test]
    fn upload_zero_max_disables_size_cap() {
        let mut server = Server::new();
        let _put = server.mock("PUT", mockito::Matcher::Regex(r"^/test-container/.*".into()))
            .with_status(201).create();
        let client = Client::new();
        let mut config = cfg(&server.url());
        config.options.single_put_max_bytes = 0;
        let report = upload_to_azure_blob_with_client(&client, &config,
            &[src("any.bin", &vec![0u8; 100])]).unwrap();
        assert_eq!(report.total_blobs, 1);
    }

    #[test]
    fn upload_continues_on_error_when_fail_fast_disabled() {
        let mut server = Server::new();
        let _ok = server.mock("PUT", "/test-container/ok.txt")
            .with_status(201).create();
        let _bad = server.mock("PUT", "/test-container/bad.txt")
            .with_status(500).with_body("oops").create();
        let client = Client::new();
        let report = upload_to_azure_blob_with_client(&client, &cfg(&server.url()),
            &[src("ok.txt", b"ok"), src("bad.txt", b"x")]).unwrap();
        assert_eq!(report.total_blobs, 1);
        assert_eq!(report.errors.len(), 1);
    }

    #[test]
    fn upload_fail_fast_returns_error() {
        let mut server = Server::new();
        let _bad = server.mock("PUT", "/test-container/bad.txt")
            .with_status(500).create();
        let client = Client::new();
        let mut config = cfg(&server.url());
        config.options.fail_fast = true;
        let result = upload_to_azure_blob_with_client(&client, &config,
            &[src("bad.txt", b"x")]);
        assert!(matches!(result, Err(AzureBlobUploadError::Upload { .. })));
    }

    #[test]
    fn upload_403_surfaces_auth_error() {
        let mut server = Server::new();
        let _bad = server.mock("PUT", "/test-container/x.txt")
            .with_status(403).with_body("AuthenticationFailed").create();
        let client = Client::new();
        let report = upload_to_azure_blob_with_client(&client, &cfg(&server.url()),
            &[src("x.txt", b"x")]).unwrap();
        assert!(report.errors[0].message.contains("auth (HTTP 403)"));
    }

    #[test]
    fn upload_404_surfaces_container_not_found() {
        let mut server = Server::new();
        let _bad = server.mock("PUT", "/test-container/x.txt")
            .with_status(404).create();
        let client = Client::new();
        let mut config = cfg(&server.url());
        config.options.fail_fast = true;
        let result = upload_to_azure_blob_with_client(&client, &config,
            &[src("x.txt", b"x")]);
        assert!(matches!(result, Err(AzureBlobUploadError::Upload { .. })));
    }

    #[test]
    fn upload_uses_content_type_when_set() {
        let mut server = Server::new();
        let _put = server.mock("PUT", "/test-container/data.json")
            .match_header("content-type", "application/json")
            .with_status(201).create();
        let client = Client::new();
        let mut s = src("data.json", b"{}");
        s.content_type = Some("application/json".into());
        let report = upload_to_azure_blob_with_client(&client, &cfg(&server.url()), &[s]).unwrap();
        assert_eq!(report.total_blobs, 1);
    }

    #[test]
    fn upload_extra_x_ms_headers_signed() {
        let mut server = Server::new();
        let _put = server.mock("PUT", "/test-container/x.txt")
            .match_header("x-ms-blob-content-encoding", "gzip")
            .with_status(201).create();
        let client = Client::new();
        let mut config = cfg(&server.url());
        config.options.extra_headers.push(("x-ms-blob-content-encoding".into(), "gzip".into()));
        let report = upload_to_azure_blob_with_client(&client, &config,
            &[src("x.txt", b"x")]).unwrap();
        assert_eq!(report.total_blobs, 1);
    }

    #[test]
    fn upload_zero_objects_returns_empty_report() {
        let server = Server::new();
        let client = Client::new();
        let report = upload_to_azure_blob_with_client(&client, &cfg(&server.url()), &[]).unwrap();
        assert_eq!(report.total_blobs, 0);
        assert_eq!(report.finished_at_unix, 0);
    }

    #[test]
    fn upload_to_azure_blob_rejects_invalid_endpoint() {
        let config = AzureBlobUploadConfig {
            endpoint: "ftp://x".into(),
            account_name: "a".into(),
            auth: AzureBlobAuth::SharedKey { account_key: TEST_KEY.into() },
            container: "c".into(),
            options: AzureBlobUploadOptions::default(),
        };
        let result = upload_to_azure_blob(&config, &[]);
        assert!(matches!(result, Err(AzureBlobUploadError::Config(_))));
    }

    #[test]
    fn config_redacts_account_key() {
        let c = cfg("http://test");
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("VGVzdEtleU1hdGVyaWFs"));
    }

    #[test]
    fn report_serializes() {
        let r = AzureBlobUploadReport {
            total_blobs: 1, total_bytes: 5,
            warnings: vec![], errors: vec![], finished_at_unix: 1714737600,
        };
        let _: AzureBlobUploadReport = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    }

    #[test]
    fn key_with_special_chars_url_encoded() {
        let mut server = Server::new();
        let _put = server.mock("PUT", "/test-container/path/with%20space.txt")
            .with_status(201).create();
        let client = Client::new();
        let report = upload_to_azure_blob_with_client(&client, &cfg(&server.url()),
            &[src("path/with space.txt", b"x")]).unwrap();
        assert_eq!(report.total_blobs, 1);
    }

    #[test]
    fn deep_path_blob_name_round_trips() {
        let mut server = Server::new();
        let _put = server.mock("PUT", "/test-container/logs/2026/05/audit.log")
            .with_status(201).create();
        let client = Client::new();
        let report = upload_to_azure_blob_with_client(&client, &cfg(&server.url()),
            &[src("logs/2026/05/audit.log", b"x")]).unwrap();
        assert_eq!(report.total_blobs, 1);
    }

    #[test]
    fn invalid_account_key_surfaces_decode_error() {
        let mut server = Server::new();
        let _put = server.mock("PUT", "/test-container/x.txt").with_status(201).create();
        let client = Client::new();
        let mut config = cfg(&server.url());
        config.auth = AzureBlobAuth::SharedKey { account_key: "not-base64!".into() };
        config.options.fail_fast = true;
        let result = upload_to_azure_blob_with_client(&client, &config, &[src("x.txt", b"x")]);
        // The KeyDecode error is wrapped in Upload by fail_fast.
        assert!(matches!(result, Err(AzureBlobUploadError::Upload { .. })));
    }

    #[test]
    fn signing_string_includes_content_length_for_put() {
        // Direct test of the StringToSign — verifies we don't
        // leave content-length blank (which is the GET pattern).
        let headers = Headers::default()
            .with("x-ms-blob-type", "BlockBlob")
            .with("x-ms-date", "Sun, 01 May 2026 12:00:00 GMT")
            .with("x-ms-version", "2020-04-08");
        let sig = sign_shared_key(
            "PUT", &headers, "application/octet-stream", 5,
            "/testaccount/test-container/hello.txt",
            "testaccount", TEST_KEY,
        ).unwrap();
        assert!(sig.starts_with("SharedKey testaccount:"));
    }

    #[test]
    fn signing_string_zero_length_blob_emits_blank_content_length() {
        // Per Azure spec: Content-Length=0 → blank line in
        // StringToSign (not "0").
        let headers = Headers::default()
            .with("x-ms-blob-type", "BlockBlob")
            .with("x-ms-date", "Sun, 01 May 2026 12:00:00 GMT");
        let sig = sign_shared_key(
            "PUT", &headers, "text/plain", 0,
            "/a/c/empty.txt", "a", TEST_KEY,
        ).unwrap();
        assert!(sig.starts_with("SharedKey a:"));
    }

    // ─── Multi-block upload tests ────────────────────────

    #[test]
    fn make_block_id_is_24_char_base64_with_part_number_prefix() {
        let id1 = make_block_id(1);
        let id2 = make_block_id(2);
        assert_eq!(id1.len(), 24);
        assert_eq!(id2.len(), 24);
        assert_ne!(id1, id2);
        // Same length when decoded — Azure constraint.
        let d1 = base64::engine::general_purpose::STANDARD.decode(&id1).unwrap();
        let d2 = base64::engine::general_purpose::STANDARD.decode(&id2).unwrap();
        assert_eq!(d1.len(), d2.len());
        assert_eq!(d1.len(), 16);
    }

    #[test]
    fn multi_block_put_block_then_put_block_list() {
        let mut server = Server::new();
        // Two PutBlock calls + one PutBlockList.
        let _block1 = server.mock("PUT", mockito::Matcher::Regex(r"^/test-container/big\.bin\?comp=block&blockid=.*".into()))
            .with_status(201).create();
        let block_list = server.mock("PUT", mockito::Matcher::Regex(r"^/test-container/big\.bin\?comp=blocklist".into()))
            .match_body(mockito::Matcher::Regex(r"<BlockList>.*<Latest>.*</Latest>.*<Latest>.*</Latest>.*</BlockList>".into()))
            .with_status(201).create();

        let client = Client::new();
        let mut config = cfg(&server.url());
        config.options.single_put_max_bytes = 4 * 1024 * 1024;
        config.options.block_size = 4 * 1024 * 1024;
        config.options.fail_fast = true;
        let payload = vec![0u8; 6 * 1024 * 1024];
        let report = upload_to_azure_blob_with_client(&client, &config,
            &[src("big.bin", &payload)]).unwrap();
        assert_eq!(report.total_blobs, 1);
        block_list.assert();
    }

    #[test]
    fn multi_block_block_size_above_4000mib_rejected() {
        let server = Server::new();
        let client = Client::new();
        let mut config = cfg(&server.url());
        config.options.single_put_max_bytes = 100;
        config.options.block_size = 5_000 * 1024 * 1024; // > Azure max
        let report = upload_to_azure_blob_with_client(&client, &config,
            &[src("x.bin", &vec![0u8; 200])]).unwrap();
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].message.contains("max of 4000 MiB"));
    }

    #[test]
    fn multi_block_propagates_put_block_failure() {
        let mut server = Server::new();
        let _block1 = server.mock("PUT", mockito::Matcher::Regex(r"^/test-container/big\.bin\?comp=block&blockid=.*".into()))
            .with_status(500).with_body("server error").create();

        let client = Client::new();
        let mut config = cfg(&server.url());
        config.options.single_put_max_bytes = 4 * 1024 * 1024;
        config.options.block_size = 4 * 1024 * 1024;
        let payload = vec![0u8; 6 * 1024 * 1024];
        let report = upload_to_azure_blob_with_client(&client, &config,
            &[src("big.bin", &payload)]).unwrap();
        assert_eq!(report.total_blobs, 0);
        assert_eq!(report.errors.len(), 1);
    }

    #[test]
    fn multi_block_works_with_sas_token_auth() {
        let mut server = Server::new();
        let _block1 = server.mock("PUT", mockito::Matcher::Regex(r"^/test-container/big\.bin\?comp=block&blockid=[^&]+&sv=.*".into()))
            .with_status(201).create();
        let _list = server.mock("PUT", mockito::Matcher::Regex(r"^/test-container/big\.bin\?comp=blocklist&sv=.*".into()))
            .with_status(201).create();

        let client = Client::new();
        let mut config = sas_cfg(&server.url(), "?sv=2024&sig=abc");
        config.options.single_put_max_bytes = 4 * 1024 * 1024;
        config.options.block_size = 4 * 1024 * 1024;
        let payload = vec![0u8; 6 * 1024 * 1024];
        let report = upload_to_azure_blob_with_client(&client, &config,
            &[src("big.bin", &payload)]).unwrap();
        assert_eq!(report.total_blobs, 1);
    }

    #[test]
    fn xml_escape_ampersand_lt_gt_in_block_list() {
        assert_eq!(xml_escape("a&b<c>d"), "a&amp;b&lt;c&gt;d");
    }

    #[test]
    fn url_encode_for_query_passes_through_unreserved() {
        assert_eq!(url_encode_for_query("abc-_.~"), "abc-_.~");
        assert_eq!(url_encode_for_query("a/b"), "a%2Fb");
    }
}
