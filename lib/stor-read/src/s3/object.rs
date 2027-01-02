//! FILES AS OBJECTS — what a restore or a migration into a bucket needs
//! beyond the [`Storage`](crate::backend::Storage) verbs: an object with its
//! user metadata, a file sent in parts without holding it in memory, an
//! upload that goes on where a broken one ended, a read into a writer, and a
//! listing whose keys survive characters XML cannot carry.
//!
//! - **checksums**: every PUT and every part carries the SHA-256 of its body
//!   in the signature, so the store refuses a body that arrived changed; a
//!   finished upload's size is read back.
//! - **resume**: a multipart upload that broke off keeps its parts in the
//!   bucket; the next upload of the same key finds it, compares each part
//!   (size and MD5 = the part's ETag) with the file and sends only the rest.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

use md5::Md5;
use sha2::{Digest, Sha256};

use super::{canonical_query_string, extract_tag, http_error, is_truncated, rfc3339_to_unix, xml_unescape, ObjectInfo, S3Storage};
use crate::backend::StorageError;

/// The prefix of user metadata headers.
const META: &str = "x-amz-meta-";
/// S3's bound on an object's user metadata (names and values, UTF-8 bytes).
pub const META_MAX: usize = 2048;
/// S3's bound on a key, in bytes.
pub const KEY_MAX: usize = 1024;
/// Parts of one file sent at the same time.
const PART_WORKERS: usize = 4;

/// THE SYSTEM HEADERS of an object that are its own and move with it: what it
/// is, how it is to be served, and what keeps it from being deleted.
pub const SYSTEM_HEADERS: [&str; 9] = [
    "content-type",
    "cache-control",
    "content-disposition",
    "content-encoding",
    "content-language",
    "expires",
    "x-amz-object-lock-mode",
    "x-amz-object-lock-retain-until-date",
    "x-amz-object-lock-legal-hold",
];

/// The content types a store gives an object nobody gave one.
const NO_CONTENT_TYPE: [&str; 2] = ["binary/octet-stream", "application/octet-stream"];

/// What a HEAD says of an object.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectHead {
    pub size: u64,
    pub etag: String,
    /// user metadata, the names without `x-amz-meta-`, lower case
    pub meta: BTreeMap<String, String>,
    /// [`SYSTEM_HEADERS`] the object has
    pub system: BTreeMap<String, String>,
}

/// What an upload sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PutOutcome {
    /// bytes sent by this upload
    pub bytes_sent: u64,
    /// parts of a multipart upload (0 = one PUT)
    pub parts: u32,
    /// parts an earlier, broken upload had already stored
    pub parts_kept: u32,
}

fn headers(meta: &[(String, String)]) -> Vec<(String, String)> {
    meta.iter().map(|(k, v)| (format!("{META}{k}"), v.clone())).collect()
}

/// `x-amz-tagging` of `tags`, as a PUT takes them.
pub fn tagging_header(tags: &[(String, String)]) -> String {
    canonical_query_string(tags)
}

/// A store takes an object lock only with the body's MD5.
fn with_md5(h: &mut Vec<(String, String)>, body: &[u8]) {
    use base64::Engine as _;
    if h.iter().any(|(k, _)| k.starts_with("x-amz-object-lock-")) {
        h.push(("content-md5".into(), base64::engine::general_purpose::STANDARD.encode(Md5::digest(body))));
    }
}

fn borrowed(h: &[(String, String)]) -> Vec<(&str, String)> {
    h.iter().map(|(k, v)| (k.as_str(), v.clone())).collect()
}

fn io(what: &str, path: &Path, e: std::io::Error) -> StorageError {
    StorageError::Backend(format!("{what} {}: {e}", path.display()))
}

impl S3Storage {
    /// Write `data` as `key` with its user metadata, in one PUT.
    pub fn put_with_meta(&self, key: &str, data: &[u8], meta: &[(String, String)]) -> Result<PutOutcome, StorageError> {
        self.put_with(key, data, meta, &[])
    }

    /// [`Self::put_with_meta`] with headers of the object's own (`content-type`,
    /// `x-amz-tagging`, object lock), the names as the request takes them.
    pub fn put_with(&self, key: &str, data: &[u8], meta: &[(String, String)], own: &[(String, String)]) -> Result<PutOutcome, StorageError> {
        let mut h = headers(meta);
        h.extend_from_slice(own);
        with_md5(&mut h, data);
        let st = self.put_inner(key, data, &borrowed(&h))?;
        Ok(PutOutcome { bytes_sent: st.bytes_written, ..Default::default() })
    }

    /// Write the file at `path` as `key` with its user metadata. A file above
    /// the profile's part size goes in parts, read one part at a time; an
    /// earlier upload of the key that broke off is continued. A failure
    /// leaves the parts already sent for the next attempt.
    pub fn put_file_with_meta(&self, key: &str, path: &Path, meta: &[(String, String)]) -> Result<PutOutcome, StorageError> {
        self.put_file_with(key, path, meta, &[])
    }

    /// [`Self::put_file_with_meta`] with headers of the object's own.
    pub fn put_file_with(&self, key: &str, path: &Path, meta: &[(String, String)], own: &[(String, String)]) -> Result<PutOutcome, StorageError> {
        Self::check_key(key)?;
        let len = std::fs::metadata(path).map_err(|e| io("stat", path, e))?.len();
        let size = self.part_size(len);
        if len <= size {
            let data = std::fs::read(path).map_err(|e| io("read", path, e))?;
            return self.put_with(key, &data, meta, own);
        }
        let object = self.object_path(key);
        let (upload, kept) = match self.open_upload(key)? {
            Some(id) => {
                let parts = self.parts_of(&object, &id)?;
                (id, parts)
            }
            None => (self.create_upload(key, &object, meta, own)?, BTreeMap::new()),
        };
        let count = len.div_ceil(size) as usize;
        let next = AtomicUsize::new(0);
        let sent = AtomicU64::new(0);
        let reused = AtomicU64::new(0);
        let done: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());
        let failed: Mutex<Option<StorageError>> = Mutex::new(None);
        std::thread::scope(|s| {
            for _ in 0..PART_WORKERS.min(count) {
                s.spawn(|| {
                    let part = |i: usize| -> Result<(u32, String), StorageError> {
                        let n = (i + 1) as u32;
                        let off = i as u64 * size;
                        let want = size.min(len - off) as usize;
                        let mut f = std::fs::File::open(path).map_err(|e| io("open", path, e))?;
                        f.seek(SeekFrom::Start(off)).map_err(|e| io("seek", path, e))?;
                        let mut buf = vec![0u8; want];
                        f.read_exact(&mut buf).map_err(|e| io("read", path, e))?;
                        if let Some((etag, _)) = kept.get(&n).filter(|(_, l)| *l == want as u64) {
                            if etag.trim_matches('"').eq_ignore_ascii_case(&hex::encode(Md5::digest(&buf))) {
                                reused.fetch_add(1, Ordering::Relaxed);
                                return Ok((n, etag.clone()));
                            }
                        }
                        let q = canonical_query_string(&[("partNumber".into(), n.to_string()), ("uploadId".into(), upload.clone())]);
                        let hash = hex::encode(Sha256::digest(&buf));
                        let mut md5 = Vec::new();
                        if own.iter().any(|(k, _)| k.starts_with("x-amz-object-lock-")) {
                            use base64::Engine as _;
                            md5.push(("content-md5", base64::engine::general_purpose::STANDARD.encode(Md5::digest(&buf))));
                        }
                        let resp = self.send("PUT", &object, &q, &hash, buf, &md5)?;
                        let st = resp.status().as_u16();
                        if !(200..300).contains(&st) {
                            return Err(http_error(st, resp));
                        }
                        sent.fetch_add(want as u64, Ordering::Relaxed);
                        let etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
                        Ok((n, etag))
                    };
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= count || failed.lock().map(|f| f.is_some()).unwrap_or(true) {
                            return;
                        }
                        match part(i) {
                            Ok((n, etag)) => {
                                if let Ok(mut d) = done.lock() {
                                    d.insert(n, etag);
                                }
                            }
                            Err(e) => {
                                if let Ok(mut f) = failed.lock() {
                                    f.get_or_insert(e);
                                }
                                return;
                            }
                        }
                    }
                });
            }
        });
        if let Some(e) = failed.into_inner().unwrap_or_else(|p| p.into_inner()) {
            return Err(e);
        }
        let done = done.into_inner().unwrap_or_else(|p| p.into_inner());
        self.complete_upload(key, &object, &upload, &done, len)?;
        // what the bucket holds now is the file's length, or it is no copy
        match self.head_meta(key)? {
            // a continued upload keeps the metadata it was created with
            Some(h) if h.size == len => {
                if meta.iter().any(|(k, v)| h.meta.get(&k.to_ascii_lowercase()) != Some(v)) || own.iter().any(|(k, v)| SYSTEM_HEADERS.contains(&k.as_str()) && h.system.get(k) != Some(v)) {
                    self.set_headers(key, len, meta, own)?;
                }
            }
            Some(h) => return Err(StorageError::Backend(format!("{key}: {} byte(s) in the bucket, {len} sent", h.size))),
            None => return Err(StorageError::Backend(format!("{key}: not in the bucket after its upload"))),
        }
        self.bump_stats(|s| {
            s.bytes_written += len;
            s.objects_written += 1;
        });
        Ok(PutOutcome {
            bytes_sent: sent.into_inner(),
            parts: count as u32,
            parts_kept: reused.into_inner() as u32,
        })
    }

    fn create_upload(&self, key: &str, object: &str, meta: &[(String, String)], own: &[(String, String)]) -> Result<String, StorageError> {
        let mut h = headers(meta);
        h.extend_from_slice(own);
        let q = canonical_query_string(&[("uploads".into(), String::new())]);
        let resp = self.send("POST", object, &q, &hex::encode(Sha256::digest([])), Vec::new(), &borrowed(&h))?;
        let st = resp.status().as_u16();
        if !(200..300).contains(&st) {
            return Err(http_error(st, resp));
        }
        let body = resp.text().map_err(|e| StorageError::Backend(format!("create multipart {key}: {e}")))?;
        extract_tag(&body, "UploadId")
            .map(|v| xml_unescape(&v))
            .ok_or_else(|| StorageError::Backend(format!("create multipart {key}: no UploadId in the answer")))
    }

    /// The newest unfinished upload of exactly `key` (none, or a gateway that
    /// lists no uploads: `None`, the file is sent from its first part).
    fn open_upload(&self, key: &str) -> Result<Option<String>, StorageError> {
        let q = canonical_query_string(&[("prefix".into(), key.to_string()), ("uploads".into(), String::new())]);
        let resp = self.send_empty("GET", &self.bucket_path(), &q)?;
        if !(200..300).contains(&resp.status().as_u16()) {
            return Ok(None);
        }
        let body = resp.text().map_err(|e| StorageError::Backend(format!("list uploads of {key}: {e}")))?;
        let mut found = None;
        let mut rest = body.as_str();
        while let Some(start) = rest.find("<Upload>") {
            let after = &rest[start + "<Upload>".len()..];
            let Some(end) = after.find("</Upload>") else { break };
            let block = &after[..end];
            if extract_tag(block, "Key").is_some_and(|k| xml_unescape(&k) == key) {
                if let Some(id) = extract_tag(block, "UploadId") {
                    found = Some(xml_unescape(&id));
                }
            }
            rest = &after[end..];
        }
        Ok(found)
    }

    /// The parts an unfinished upload holds: number → (ETag, size).
    fn parts_of(&self, object: &str, upload: &str) -> Result<BTreeMap<u32, (String, u64)>, StorageError> {
        let mut out = BTreeMap::new();
        let mut marker: Option<String> = None;
        loop {
            let mut params = vec![("uploadId".to_string(), upload.to_string())];
            if let Some(m) = &marker {
                params.push(("part-number-marker".into(), m.clone()));
            }
            let resp = self.send_empty("GET", object, &canonical_query_string(&params))?;
            let st = resp.status().as_u16();
            if !(200..300).contains(&st) {
                return Err(http_error(st, resp));
            }
            let body = resp.text().map_err(|e| StorageError::Backend(format!("list parts: {e}")))?;
            let mut rest = body.as_str();
            while let Some(start) = rest.find("<Part>") {
                let after = &rest[start + "<Part>".len()..];
                let Some(end) = after.find("</Part>") else { break };
                let b = &after[..end];
                if let (Some(n), Some(e), Some(s)) = (
                    extract_tag(b, "PartNumber").and_then(|v| v.trim().parse().ok()),
                    extract_tag(b, "ETag").map(|v| xml_unescape(&v)),
                    extract_tag(b, "Size").and_then(|v| v.trim().parse().ok()),
                ) {
                    out.insert(n, (e, s));
                }
                rest = &after[end..];
            }
            let next = extract_tag(&body, "NextPartNumberMarker").filter(|m| !m.is_empty() && m != "0");
            if !is_truncated(&body) || next.is_none() || next == marker {
                return Ok(out);
            }
            marker = next;
        }
    }

    fn complete_upload(&self, key: &str, object: &str, upload: &str, parts: &BTreeMap<u32, String>, size: u64) -> Result<(), StorageError> {
        let parts: Vec<(u32, String)> = parts.iter().map(|(n, t)| (*n, t.clone())).collect();
        self.complete(key, object, upload, &parts, size)
    }

    /// Give `key` (of `size` bytes) new user metadata without sending its
    /// content again: the object copied onto itself inside the store.
    pub fn set_meta(&self, key: &str, size: u64, meta: &[(String, String)]) -> Result<(), StorageError> {
        self.set_headers(key, size, meta, &[])
    }

    /// [`Self::set_meta`] with headers of the object's own. Without an
    /// `x-amz-tagging` the object keeps its tags.
    pub fn set_headers(&self, key: &str, size: u64, meta: &[(String, String)], own: &[(String, String)]) -> Result<(), StorageError> {
        Self::check_key(key)?;
        let object = self.object_path(key);
        let empty = hex::encode(Sha256::digest([]));
        let source = format!("/{}/{}", self.config.bucket, super::uri_encode(key, false));
        let answer = |resp: reqwest::blocking::Response| -> Result<String, StorageError> {
            let st = resp.status().as_u16();
            if !(200..300).contains(&st) {
                return Err(http_error(st, resp));
            }
            let body = resp.text().map_err(|e| StorageError::Backend(format!("copy {key}: {e}")))?;
            if body.contains("<Error>") {
                return Err(StorageError::Backend(format!("copy {key}: {}", extract_tag(&body, "Code").unwrap_or_else(|| "Error".into()))));
            }
            Ok(body)
        };
        if size <= super::SINGLE_PUT_MAX {
            let mut h = headers(meta);
            h.push(("x-amz-copy-source".into(), source));
            h.push(("x-amz-metadata-directive".into(), "REPLACE".into()));
            if own.iter().any(|(k, _)| k == "x-amz-tagging") {
                h.push(("x-amz-tagging-directive".into(), "REPLACE".into()));
            }
            h.extend_from_slice(own);
            answer(self.send("PUT", &object, "", &empty, Vec::new(), &borrowed(&h))?)?;
            return Ok(());
        }
        // above what one copy takes: copied in parts
        let upload = self.create_upload(key, &object, meta, own)?;
        let mut parts = BTreeMap::new();
        let (mut off, mut n) = (0u64, 1u32);
        while off < size {
            let end = size.min(off + (1 << 30));
            let q = canonical_query_string(&[("partNumber".into(), n.to_string()), ("uploadId".into(), upload.clone())]);
            let h = [("x-amz-copy-source", source.clone()), ("x-amz-copy-source-range", format!("bytes={off}-{}", end - 1))];
            let body = answer(self.send("PUT", &object, &q, &empty, Vec::new(), &h)?)?;
            parts.insert(n, extract_tag(&body, "ETag").map(|v| xml_unescape(&v)).unwrap_or_default());
            off = end;
            n += 1;
        }
        self.complete_upload(key, &object, &upload, &parts, size)
    }

    /// Size, ETag and user metadata of `key`; `None` = no such object.
    pub fn head_meta(&self, key: &str) -> Result<Option<ObjectHead>, StorageError> {
        Self::check_key(key)?;
        let resp = self.send_empty("HEAD", &self.object_path(key), "")?;
        let st = resp.status().as_u16();
        if st == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&st) {
            return Err(http_error(st, resp));
        }
        let text = |k: &str| resp.headers().get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
        Ok(Some(ObjectHead {
            size: text("content-length").and_then(|v| v.trim().parse().ok()).unwrap_or(0),
            etag: text("etag").unwrap_or_default(),
            meta: resp
                .headers()
                .iter()
                .filter_map(|(k, v)| Some((k.as_str().strip_prefix(META)?.to_string(), v.to_str().ok()?.to_string())))
                .collect(),
            system: SYSTEM_HEADERS
                .iter()
                .filter_map(|k| Some((k.to_string(), text(k)?)))
                .filter(|(k, v)| !v.is_empty() && !(k == "content-type" && NO_CONTENT_TYPE.contains(&v.as_str())))
                .collect(),
        }))
    }

    /// The tags of `key`, by name; `None` = the store keeps no tags.
    pub fn get_tags(&self, key: &str) -> Result<Option<Vec<(String, String)>>, StorageError> {
        Self::check_key(key)?;
        let q = canonical_query_string(&[("tagging".into(), String::new())]);
        let resp = self.send_empty("GET", &self.object_path(key), &q)?;
        let st = resp.status().as_u16();
        if st == 501 || st == 405 {
            return Ok(None);
        }
        if !(200..300).contains(&st) {
            return Err(http_error(st, resp));
        }
        let body = resp.text().map_err(|e| StorageError::Backend(format!("tags of {key}: {e}")))?;
        let mut tags: Vec<(String, String)> = body
            .split("<Tag>")
            .skip(1)
            .filter_map(|t| Some((xml_unescape(&extract_tag(t, "Key")?), xml_unescape(&extract_tag(t, "Value").unwrap_or_default()))))
            .collect();
        tags.sort();
        Ok(Some(tags))
    }

    /// How many OLDER versions each key under `prefix` has (keys with none are
    /// left out); `None` = the store keeps no versions.
    pub fn older_versions(&self, prefix: &str) -> Result<Option<BTreeMap<String, u64>>, StorageError> {
        let mut out = BTreeMap::new();
        let mut at: Vec<(String, String)> = Vec::new();
        loop {
            let mut params: Vec<(String, String)> = vec![("encoding-type".into(), "url".into()), ("prefix".into(), prefix.to_string()), ("versions".into(), String::new())];
            params.extend(at.clone());
            let resp = self.send_empty("GET", &self.bucket_path(), &canonical_query_string(&params))?;
            let st = resp.status().as_u16();
            if st == 501 || st == 405 {
                return Ok(None);
            }
            if !(200..300).contains(&st) {
                return Err(http_error(st, resp));
            }
            let body = resp.text().map_err(|e| StorageError::Backend(format!("list versions of {prefix}: {e}")))?;
            let encoded = extract_tag(&body, "EncodingType").is_some_and(|e| e.trim().eq_ignore_ascii_case("url"));
            let decode = |k: String| {
                let k = xml_unescape(&k);
                if encoded { fndn_prim::sigv4::percent_decode(&k.replace('+', "%20")) } else { k }
            };
            for v in body.split("<Version>").skip(1) {
                let v = v.split("</Version>").next().unwrap_or(v);
                if extract_tag(v, "IsLatest").is_some_and(|l| l.trim() == "false") {
                    if let Some(k) = extract_tag(v, "Key") {
                        *out.entry(decode(k)).or_insert(0) += 1;
                    }
                }
            }
            if !extract_tag(&body, "IsTruncated").is_some_and(|t| t.trim() == "true") {
                return Ok(Some(out));
            }
            let next = |tag: &str, as_: &str| extract_tag(&body, tag).map(|v| (as_.to_string(), decode(v)));
            let following: Vec<(String, String)> = [next("NextKeyMarker", "key-marker"), next("NextVersionIdMarker", "version-id-marker")].into_iter().flatten().collect();
            if following.is_empty() || following == at {
                return Err(StorageError::Backend(format!("list versions of {prefix}: the list is cut and names no next page")));
            }
            at = following;
        }
    }

    /// Copy `key` into `out`; the bytes copied, `None` = no such object.
    pub fn get_object_to(&self, key: &str, out: &mut dyn Write) -> Result<Option<u64>, StorageError> {
        Self::check_key(key)?;
        let mut resp = self.send_empty("GET", &self.object_path(key), "")?;
        let st = resp.status().as_u16();
        if st == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&st) {
            return Err(http_error(st, resp));
        }
        let want = resp.content_length();
        let n = std::io::copy(&mut resp, out).map_err(|e| StorageError::Backend(format!("read {key}: {e}")))?;
        if want.is_some_and(|w| w != n) {
            return Err(StorageError::Backend(format!("{key}: {n} byte(s) read of {}", want.unwrap_or(0))));
        }
        self.bump_stats(|s| {
            s.bytes_read += n;
            s.objects_read += 1;
        });
        Ok(Some(n))
    }

    /// Every object under `prefix`, the keys asked for URL-encoded: a file
    /// name may hold characters (a line feed, a control character) an XML
    /// listing cannot carry. A gateway that ignores the request answers
    /// plain keys, and says so by leaving `EncodingType` out.
    pub fn list_tree(&self, prefix: &str) -> Result<Vec<ObjectInfo>, StorageError> {
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        let path = self.bucket_path();
        loop {
            let mut params: Vec<(String, String)> = vec![
                ("list-type".into(), "2".into()),
                ("encoding-type".into(), "url".into()),
                ("max-keys".into(), self.profile.max_keys.to_string()),
                ("prefix".into(), prefix.to_string()),
            ];
            if let Some(t) = &token {
                params.push(("continuation-token".into(), t.clone()));
            }
            let resp = self.send_empty("GET", &path, &canonical_query_string(&params))?;
            let st = resp.status().as_u16();
            if !(200..300).contains(&st) {
                return Err(http_error(st, resp));
            }
            let body = resp.text().map_err(|e| StorageError::Backend(format!("read list body: {e}")))?;
            let encoded = extract_tag(&body, "EncodingType").is_some_and(|e| e.trim().eq_ignore_ascii_case("url"));
            let mut rest = body.as_str();
            while let Some(start) = rest.find("<Contents>") {
                let after = &rest[start + "<Contents>".len()..];
                let Some(end) = after.find("</Contents>") else { break };
                let b = &after[..end];
                if let Some(k) = extract_tag(b, "Key") {
                    let k = xml_unescape(&k);
                    out.push(ObjectInfo {
                        key: if encoded { fndn_prim::sigv4::percent_decode(&k.replace('+', "%20")) } else { k },
                        size: extract_tag(b, "Size").and_then(|v| v.trim().parse().ok()).unwrap_or(0),
                        mtime: extract_tag(b, "LastModified").map(|v| rfc3339_to_unix(v.trim())).unwrap_or(0),
                    });
                }
                rest = &after[end..];
            }
            token = super::next_page(prefix, &body, token.as_deref())?;
            if token.is_none() {
                return Ok(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base_stor::s3_profile::S3Profile;
    use mockito::{Matcher, Server};

    fn store(url: &str) -> S3Storage {
        let mut p = S3Profile::named("");
        (p.multipart_floor, p.retry_tries) = (10, 1);
        S3Storage::new(super::super::S3Config {
            endpoint: url.into(),
            region: "us-east-1".into(),
            access_key_id: "ak".into(),
            secret_access_key: "sk".into(),
            bucket: "b".into(),
            path_style: true,
            profile: String::new(),
        })
        .unwrap()
        .with_profile(p)
    }

    fn q(s: &str) -> Matcher {
        Matcher::Regex(s.into())
    }

    /// The first part of a broken upload is in the bucket: only the second
    /// is sent, and metadata that changed since is corrected by a copy.
    #[test]
    fn a_broken_upload_goes_on_where_it_ended() {
        let f = std::env::temp_dir().join(format!("stor-read-resume-{}", std::process::id()));
        std::fs::write(&f, b"0123456789abcdef").unwrap();
        let etag = hex::encode(Md5::digest(b"0123456789"));
        let mut s = Server::new();
        let list = s.mock("GET", "/b").match_query(q("uploads")).with_body(
            "<R><Upload><Key>k.bin.old</Key><UploadId>U0</UploadId></Upload><Upload><Key>k.bin</Key><UploadId>U1</UploadId></Upload></R>").create();
        let parts = s.mock("GET", "/b/k.bin").match_query(q("uploadId=U1")).with_body(format!(
            "<R><IsTruncated>false</IsTruncated><Part><PartNumber>1</PartNumber><ETag>&quot;{etag}&quot;</ETag><Size>10</Size></Part></R>")).create();
        let first = s.mock("PUT", "/b/k.bin").match_query(q("partNumber=1")).expect(0).create();
        let second = s.mock("PUT", "/b/k.bin").match_query(q("partNumber=2")).match_body("abcdef").with_header("etag", "\"e2\"").create();
        let done = s.mock("POST", "/b/k.bin").match_query(q("uploadId=U1")).match_body(q("(?s)<PartNumber>1</PartNumber>.*<PartNumber>2</PartNumber>")).with_body("<R/>").create();
        let head = s.mock("HEAD", "/b/k.bin").with_header("content-length", "16").with_header("x-amz-meta-file-owner", "1").create();
        let copy = s.mock("PUT", "/b/k.bin").match_query(Matcher::Missing).match_header("x-amz-metadata-directive", "REPLACE")
            .match_header("x-amz-copy-source", "/b/k.bin").match_header("x-amz-meta-file-owner", "2").with_body("<R/>").create();
        let out = store(&s.url()).put_file_with_meta("k.bin", &f, &[("file-owner".into(), "2".into())]).unwrap();
        std::fs::remove_file(&f).unwrap();
        assert_eq!(out, PutOutcome { bytes_sent: 6, parts: 2, parts_kept: 1 });
        for m in [list, parts, first, second, done, head, copy] {
            m.assert();
        }
    }

    /// The system headers, the tags and the older versions of an object are
    /// read; a lock goes with the MD5 of the body.
    #[test]
    fn an_object_s_own_headers_tags_and_versions() {
        let mut s = Server::new();
        let _h = s.mock("HEAD", "/b/k").with_header("content-type", "text/csv").with_header("x-amz-object-lock-mode", "GOVERNANCE").create();
        let _t = s.mock("GET", "/b/k").match_query(q("tagging")).with_body("<Tagging><TagSet><Tag><Key>team</Key><Value>a&amp;b</Value></Tag></TagSet></Tagging>").create();
        let _v = s.mock("GET", "/b").match_query(q("versions")).with_body(
            "<R><IsTruncated>false</IsTruncated><Version><Key>k</Key><IsLatest>true</IsLatest></Version><Version><Key>k</Key><IsLatest>false</IsLatest></Version></R>").create();
        let put = s.mock("PUT", "/b/k").match_header("content-type", "text/csv").match_header("x-amz-tagging", "team=a%26b")
            .match_header("x-amz-object-lock-mode", "GOVERNANCE").match_header("content-md5", "XUFAKrxLKna5cZ2REBfFkg==").create();
        let st = store(&s.url());
        let h = st.head_meta("k").unwrap().unwrap();
        assert_eq!(h.system.get("content-type").map(String::as_str), Some("text/csv"));
        assert_eq!(st.get_tags("k").unwrap().unwrap(), [("team".to_string(), "a&b".to_string())]);
        assert_eq!(st.older_versions("").unwrap().unwrap().get("k"), Some(&1));
        let own = [("content-type".to_string(), "text/csv".to_string()), ("x-amz-tagging".into(), tagging_header(&[("team".into(), "a&b".into())])), ("x-amz-object-lock-mode".into(), "GOVERNANCE".into())];
        st.put_with("k", b"hello", &[], &own).unwrap();
        put.assert();
    }

    /// A key with a line feed, a plus and an ampersand comes back as written.
    #[test]
    fn a_listing_brings_back_every_character() {
        let mut s = Server::new();
        let _m = s.mock("GET", "/b").match_query(q("encoding-type=url")).with_body(
            "<R><EncodingType>url</EncodingType><IsTruncated>false</IsTruncated><Contents><Key>p/a%0Ab%2Bc+d%26e</Key><Size>3</Size></Contents></R>").create();
        let l = store(&s.url()).list_tree("p/").unwrap();
        assert_eq!((l[0].key.as_str(), l[0].size), ("p/a\nb+c d&e", 3));
    }

    #[test]
    fn dots_inside_a_name_are_no_climb() {
        assert!(S3Storage::check_key("a/notes..txt").is_ok());
        assert!(S3Storage::check_key("a/../b").is_err());
    }
}
