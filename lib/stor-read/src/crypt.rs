//! ENCRYPTION AT REST, CLIENT SIDE — envelope encryption as a wrapping [`Storage`].
//!
//! [`EncryptedStorage`] encrypts every object before the backend sees it and
//! decrypts on the way back; the backend (POSIX, S3, Azure, GCS, tape) holds
//! ciphertext only.
//!
//! - **Envelope:** each object gets a fresh 256-bit data key (DEK); the DEK
//!   is wrapped by a key-encryption key (KEK) of a [`KeyProvider`] and stored
//!   in the object's header with the KEK's id. Rotating the KEK re-wraps
//!   headers, never data; a provider may hold several KEKs (old ids keep
//!   decrypting).
//! - **Cipher:** AES-256-GCM in segments of [`SEGMENT`] bytes (the STREAM
//!   construction: nonce = 7 random bytes ‖ segment counter ‖ last flag), so
//!   a stream encrypts and decrypts with one segment in memory, a ranged read
//!   fetches only its segments, and truncation, reordering or a swapped
//!   segment fail authentication. The header is the first segment's
//!   associated data.
//! - **Keys:** [`StaticKeys`] holds KEKs the caller resolved — from a
//!   reference in the fleet's grammar (`env:`, `file:`, `vault:` = OpenBao
//!   through safe's resolver), see [`StaticKeys::from_reference`].
//!
//! Object format (version 1):
//!
//! ```text
//! "AOENC1\0\0"  u16 id_len  id  u16 wrapped_len  wrapped(nonce12 ‖ dek32+tag16)
//! nonce_prefix(7)  u32 segment_size   then segments: ciphertext ‖ tag16
//! ```

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use ring::rand::{SecureRandom, SystemRandom};
use stor_ioc::PosixFsFlavor;

use crate::backend::{ObjectLock, ObjectVersion, Storage, StorageError, StorageStats, WormLock};

/// The plaintext bytes of one segment.
pub const SEGMENT: usize = 64 << 10;
const MAGIC: &[u8; 8] = b"AOENC1\0\0";
const TAG: usize = 16;

/// Wraps and unwraps data keys.
pub trait KeyProvider: Send + Sync {
    /// The id of the KEK new objects are wrapped with.
    fn current(&self) -> String;
    /// Wrap `dek` with the KEK `id`.
    fn wrap(&self, id: &str, dek: &[u8; 32]) -> Result<Vec<u8>, StorageError>;
    /// Unwrap what [`KeyProvider::wrap`] made under `id`.
    fn unwrap_key(&self, id: &str, wrapped: &[u8]) -> Result<[u8; 32], StorageError>;
}

/// KEKs held in memory (AES-256-GCM key wrap), the first one named current.
pub struct StaticKeys {
    keys: BTreeMap<String, [u8; 32]>,
    current: String,
}

impl StaticKeys {
    /// One KEK named `id`.
    pub fn new(id: impl Into<String>, kek: [u8; 32]) -> Self {
        let id = id.into();
        let mut keys = BTreeMap::new();
        keys.insert(id.clone(), kek);
        Self { keys, current: id }
    }

    /// Keep `id` for decrypting older objects (not current).
    pub fn with_old(mut self, id: impl Into<String>, kek: [u8; 32]) -> Self {
        self.keys.insert(id.into(), kek);
        self
    }

    /// A KEK from a secret reference (`env:`, `file:`, `vault:…#field`,
    /// `safe://…`): 32 bytes as 64 hex digits or base64.
    pub fn from_reference(id: impl Into<String>, reference: &str) -> Result<Self, StorageError> {
        let r = fndn_prim::secret::SecretRef::parse(reference).map_err(|e| StorageError::Backend(format!("KEK reference: {e}")))?;
        let s = r.resolve("base", "storage encryption key").map_err(|e| StorageError::Backend(format!("KEK {}: {e}", r.shown())))?;
        let text = s.text().ok_or_else(|| StorageError::Backend(format!("KEK {}: not text", r.shown())))?;
        Ok(Self::new(id, parse_kek(text)?))
    }
}

/// 32 bytes from 64 hex digits or standard base64.
pub fn parse_kek(text: &str) -> Result<[u8; 32], StorageError> {
    use base64::Engine as _;
    let t = text.trim();
    let bytes = if t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit()) {
        hex::decode(t).ok()
    } else {
        base64::engine::general_purpose::STANDARD.decode(t).ok()
    };
    bytes.and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok()).ok_or_else(|| StorageError::Backend("a KEK is 32 bytes (64 hex digits or base64)".into()))
}

fn aead(key: &[u8; 32]) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).expect("32-byte AES-256 key"))
}

fn random<const N: usize>() -> Result<[u8; N], StorageError> {
    let mut b = [0u8; N];
    SystemRandom::new().fill(&mut b).map_err(|_| StorageError::Backend("no system randomness".into()))?;
    Ok(b)
}

fn auth_failed(what: &str) -> StorageError {
    StorageError::Backend(format!("encrypted object: {what} (wrong key, or the object was altered)"))
}

impl KeyProvider for StaticKeys {
    fn current(&self) -> String {
        self.current.clone()
    }
    fn wrap(&self, id: &str, dek: &[u8; 32]) -> Result<Vec<u8>, StorageError> {
        let kek = self.keys.get(id).ok_or_else(|| StorageError::Backend(format!("no KEK {id:?}")))?;
        let nonce: [u8; 12] = random()?;
        let mut buf = dek.to_vec();
        aead(kek).seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(id.as_bytes()), &mut buf).map_err(|_| auth_failed("wrap"))?;
        let mut out = nonce.to_vec();
        out.extend(buf);
        Ok(out)
    }
    fn unwrap_key(&self, id: &str, wrapped: &[u8]) -> Result<[u8; 32], StorageError> {
        let kek = self.keys.get(id).ok_or_else(|| StorageError::Backend(format!("no KEK {id:?} to decrypt this object")))?;
        if wrapped.len() != 12 + 32 + TAG {
            return Err(auth_failed("data key"));
        }
        let mut buf = wrapped[12..].to_vec();
        let nonce = Nonce::try_assume_unique_for_key(&wrapped[..12]).map_err(|_| auth_failed("data key"))?;
        let dek = aead(kek).open_in_place(nonce, Aad::from(id.as_bytes()), &mut buf).map_err(|_| auth_failed("data key"))?;
        <[u8; 32]>::try_from(&dek[..]).map_err(|_| auth_failed("data key"))
    }
}

/// The parsed header of an encrypted object.
struct Header {
    bytes: Vec<u8>,
    dek: [u8; 32],
    prefix: [u8; 7],
    segment: usize,
}

impl Header {
    fn new(keys: &dyn KeyProvider) -> Result<Self, StorageError> {
        let dek: [u8; 32] = random()?;
        let id = keys.current();
        let wrapped = keys.wrap(&id, &dek)?;
        let prefix: [u8; 7] = random()?;
        let mut bytes = MAGIC.to_vec();
        bytes.extend((id.len() as u16).to_be_bytes());
        bytes.extend(id.as_bytes());
        bytes.extend((wrapped.len() as u16).to_be_bytes());
        bytes.extend(&wrapped);
        bytes.extend(prefix);
        bytes.extend((SEGMENT as u32).to_be_bytes());
        Ok(Self { bytes, dek, prefix, segment: SEGMENT })
    }

    /// Parse from the start of an object (`Ok(None)`: more bytes needed).
    fn parse(b: &[u8], keys: &dyn KeyProvider) -> Result<Option<Self>, StorageError> {
        let need = |n: usize| b.len() < n;
        if need(10) {
            return Ok(None);
        }
        if &b[..8] != MAGIC {
            return Err(StorageError::Backend("not an encrypted object (no AOENC1 header)".into()));
        }
        let idl = u16::from_be_bytes([b[8], b[9]]) as usize;
        if need(10 + idl + 2) {
            return Ok(None);
        }
        let id = std::str::from_utf8(&b[10..10 + idl]).map_err(|_| auth_failed("header"))?;
        let wl = u16::from_be_bytes([b[10 + idl], b[11 + idl]]) as usize;
        let at = 12 + idl + wl;
        if need(at + 7 + 4) {
            return Ok(None);
        }
        let dek = keys.unwrap_key(id, &b[12 + idl..at])?;
        let mut prefix = [0u8; 7];
        prefix.copy_from_slice(&b[at..at + 7]);
        let segment = u32::from_be_bytes([b[at + 7], b[at + 8], b[at + 9], b[at + 10]]) as usize;
        if segment == 0 || segment > 64 << 20 {
            return Err(auth_failed("segment size"));
        }
        Ok(Some(Self { bytes: b[..at + 11].to_vec(), dek, prefix, segment }))
    }

    fn nonce(&self, n: u32, last: bool) -> Nonce {
        let mut v = [0u8; 12];
        v[..7].copy_from_slice(&self.prefix);
        v[7..11].copy_from_slice(&n.to_be_bytes());
        v[11] = u8::from(last);
        Nonce::assume_unique_for_key(v)
    }

    fn aad(&self, n: u32) -> Aad<Vec<u8>> {
        Aad::from(if n == 0 { self.bytes.clone() } else { Vec::new() })
    }

    fn seal(&self, n: u32, last: bool, mut pt: Vec<u8>) -> Result<Vec<u8>, StorageError> {
        aead(&self.dek).seal_in_place_append_tag(self.nonce(n, last), self.aad(n), &mut pt).map_err(|_| auth_failed("seal"))?;
        Ok(pt)
    }

    fn open(&self, n: u32, last: bool, mut ct: Vec<u8>) -> Result<Vec<u8>, StorageError> {
        let len = aead(&self.dek).open_in_place(self.nonce(n, last), self.aad(n), &mut ct).map_err(|_| auth_failed("segment"))?.len();
        ct.truncate(len);
        Ok(ct)
    }

    /// The encrypted length of `plain` bytes.
    fn sealed_len(&self, plain: u64) -> u64 {
        let segs = plain.div_ceil(self.segment as u64).max(1);
        self.bytes.len() as u64 + plain + segs * TAG as u64
    }
}

fn read_up_to(r: &mut dyn Read, n: usize) -> std::io::Result<Vec<u8>> {
    let mut b = Vec::with_capacity(n);
    r.take(n as u64).read_to_end(&mut b)?;
    Ok(b)
}

/// Encrypts a plaintext reader into the object format, one segment ahead.
struct Sealer<'a> {
    h: Header,
    src: &'a mut dyn Read,
    out: Vec<u8>,
    pos: usize,
    next: Option<Vec<u8>>,
    n: u32,
    done: bool,
}

impl Read for Sealer<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.pos >= self.out.len() {
            if self.done {
                return Ok(0);
            }
            let cur = match self.next.take() {
                Some(c) => c,
                None => read_up_to(self.src, self.h.segment)?,
            };
            // a segment is the last when the one after it is empty
            let after = if cur.len() == self.h.segment { read_up_to(self.src, self.h.segment)? } else { Vec::new() };
            let last = after.is_empty();
            let mut sealed = if self.n == 0 { self.h.bytes.clone() } else { Vec::new() };
            sealed.extend(self.h.seal(self.n, last, cur).map_err(std::io::Error::other)?);
            self.out = sealed;
            self.pos = 0;
            self.n += 1;
            self.done = last;
            self.next = (!last).then_some(after);
        }
        let k = buf.len().min(self.out.len() - self.pos);
        buf[..k].copy_from_slice(&self.out[self.pos..self.pos + k]);
        self.pos += k;
        Ok(k)
    }
}

/// Decrypts the object format from a ciphertext reader, one segment at a time.
struct Opener {
    keys: Arc<dyn KeyProvider>,
    src: Box<dyn Read + Send>,
    h: Option<Header>,
    out: Vec<u8>,
    pos: usize,
    next: Option<Vec<u8>>,
    n: u32,
    done: bool,
}

impl Read for Opener {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.pos >= self.out.len() {
            if self.done {
                return Ok(0);
            }
            if self.h.is_none() {
                let mut head = Vec::new();
                loop {
                    if let Some(h) = Header::parse(&head, &*self.keys).map_err(std::io::Error::other)? {
                        let rest = head.split_off(h.bytes.len());
                        self.next = Some(rest);
                        self.h = Some(h);
                        break;
                    }
                    let more = read_up_to(&mut self.src, 256)?;
                    if more.is_empty() {
                        return Err(std::io::Error::other(auth_failed("truncated header")));
                    }
                    head.extend(more);
                }
            }
            let h = self.h.as_ref().expect("parsed above");
            let seg = h.segment + TAG;
            let mut cur = self.next.take().unwrap_or_default();
            if cur.len() < seg {
                cur.extend(read_up_to(&mut self.src, seg - cur.len())?);
            }
            let rest = if cur.len() > seg { cur.split_off(seg) } else { Vec::new() };
            let after = if cur.len() == seg { [rest, read_up_to(&mut self.src, seg)?].concat() } else { rest };
            let last = after.is_empty();
            self.out = h.open(self.n, last, cur).map_err(std::io::Error::other)?;
            self.pos = 0;
            self.n += 1;
            self.done = last;
            self.next = (!last).then_some(after);
        }
        let k = buf.len().min(self.out.len() - self.pos);
        buf[..k].copy_from_slice(&self.out[self.pos..self.pos + k]);
        self.pos += k;
        Ok(k)
    }
}

/// Any storage, encrypted at rest on the client side.
pub struct EncryptedStorage {
    inner: Box<dyn Storage>,
    keys: Arc<dyn KeyProvider>,
}

impl EncryptedStorage {
    pub fn new(inner: Box<dyn Storage>, keys: Arc<dyn KeyProvider>) -> Self {
        Self { inner, keys }
    }

    fn seal_all(&self, data: &[u8]) -> Result<Vec<u8>, StorageError> {
        let mut out = Vec::with_capacity(data.len() + 256);
        Sealer { h: Header::new(&*self.keys)?, src: &mut &data[..], out: Vec::new(), pos: 0, next: None, n: 0, done: false }.read_to_end(&mut out).map_err(io_err)?;
        Ok(out)
    }

    fn open_all(&self, ct: Vec<u8>) -> Result<Vec<u8>, StorageError> {
        let mut out = Vec::new();
        self.opener(Box::new(std::io::Cursor::new(ct))).read_to_end(&mut out).map_err(io_err)?;
        Ok(out)
    }

    fn opener(&self, src: Box<dyn Read + Send>) -> Opener {
        Opener { keys: self.keys.clone(), src, h: None, out: Vec::new(), pos: 0, next: None, n: 0, done: false }
    }
}

/// An error from inside a reader: a wrapped StorageError keeps its text.
fn io_err(e: std::io::Error) -> StorageError {
    match e.get_ref().map(|i| i.to_string()) {
        Some(t) if e.kind() == std::io::ErrorKind::Other => StorageError::Backend(t),
        _ => StorageError::Io(e),
    }
}

impl Storage for EncryptedStorage {
    fn put_object(&self, key: &str, data: &[u8]) -> Result<StorageStats, StorageError> {
        let ct = self.seal_all(data)?;
        self.inner.put_object(key, &ct)
    }
    fn put_object_worm(&self, key: &str, data: &[u8], lock: &WormLock) -> Result<StorageStats, StorageError> {
        let ct = self.seal_all(data)?;
        self.inner.put_object_worm(key, &ct, lock)
    }
    fn put_object_stream(&self, key: &str, reader: &mut dyn Read, size: Option<u64>) -> Result<StorageStats, StorageError> {
        let h = Header::new(&*self.keys)?;
        let sealed_size = size.map(|n| h.sealed_len(n));
        let mut s = Sealer { h, src: reader, out: Vec::new(), pos: 0, next: None, n: 0, done: false };
        self.inner.put_object_stream(key, &mut s, sealed_size)
    }
    fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        self.inner.get_object(key)?.map(|ct| self.open_all(ct)).transpose()
    }
    fn get_object_reader(&self, key: &str) -> Result<Option<Box<dyn Read + Send>>, StorageError> {
        Ok(self.inner.get_object_reader(key)?.map(|r| Box::new(self.opener(r)) as Box<dyn Read + Send>))
    }
    /// Only the segments that hold the range are fetched and decrypted.
    fn get_object_range(&self, key: &str, offset: u64, len: u64) -> Result<Option<Vec<u8>>, StorageError> {
        let Some(head) = self.inner.get_object_range(key, 0, 4096)? else { return Ok(None) };
        let h = Header::parse(&head, &*self.keys)?.ok_or_else(|| auth_failed("truncated header"))?;
        if len == 0 {
            return Ok(Some(Vec::new()));
        }
        let (seg, hl) = (h.segment as u64, h.bytes.len() as u64);
        let (first, lastseg) = (offset / seg, (offset + len - 1) / seg);
        let ct_from = hl + first * (seg + TAG as u64);
        // one segment more than needed tells whether the last one read is the object's last
        let ct = self.inner.get_object_range(key, ct_from, (lastseg - first + 2) * (seg + TAG as u64))?.unwrap_or_default();
        let mut out = Vec::new();
        let chunks: Vec<&[u8]> = ct.chunks((seg + TAG as u64) as usize).collect();
        for (i, c) in chunks.iter().enumerate() {
            let n = first + i as u64;
            if n > lastseg {
                break;
            }
            let last = i + 1 == chunks.len();
            out.extend(h.open(n as u32, last, c.to_vec())?);
        }
        let skip = (offset - first * seg) as usize;
        Ok(Some(out.into_iter().skip(skip).take(len as usize).collect()))
    }
    fn head_object(&self, key: &str) -> Result<bool, StorageError> {
        self.inner.head_object(key)
    }
    fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        self.inner.delete_object(key)
    }
    fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        self.inner.list_prefix(prefix)
    }
    fn has_object_lock(&self) -> Result<bool, StorageError> {
        self.inner.has_object_lock()
    }
    fn object_lock(&self, key: &str) -> Result<ObjectLock, StorageError> {
        self.inner.object_lock(key)
    }
    fn list_versions(&self, prefix: &str) -> Result<Vec<ObjectVersion>, StorageError> {
        self.inner.list_versions(prefix)
    }
    fn delete_version(&self, key: &str, version: &str) -> Result<(), StorageError> {
        self.inner.delete_version(key, version)
    }
    fn flavor(&self) -> PosixFsFlavor {
        self.inner.flavor()
    }
    fn root_path(&self) -> Option<&Path> {
        self.inner.root_path()
    }
    fn stats(&self) -> StorageStats {
        self.inner.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::MemStorage;

    fn enc(mem: Arc<MemStorage>) -> EncryptedStorage {
        struct Shared(Arc<MemStorage>);
        impl Storage for Shared {
            fn put_object(&self, k: &str, d: &[u8]) -> Result<StorageStats, StorageError> {
                self.0.put_object(k, d)
            }
            fn get_object(&self, k: &str) -> Result<Option<Vec<u8>>, StorageError> {
                self.0.get_object(k)
            }
            fn get_object_range(&self, k: &str, o: u64, l: u64) -> Result<Option<Vec<u8>>, StorageError> {
                self.0.get_object_range(k, o, l)
            }
            fn head_object(&self, k: &str) -> Result<bool, StorageError> {
                self.0.head_object(k)
            }
            fn delete_object(&self, k: &str) -> Result<(), StorageError> {
                self.0.delete_object(k)
            }
            fn list_prefix(&self, p: &str) -> Result<Vec<String>, StorageError> {
                self.0.list_prefix(p)
            }
            fn flavor(&self) -> PosixFsFlavor {
                PosixFsFlavor::Generic
            }
            fn stats(&self) -> StorageStats {
                self.0.stats()
            }
        }
        EncryptedStorage::new(Box::new(Shared(mem)), Arc::new(StaticKeys::new("k1", [7u8; 32])))
    }

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 31 % 251) as u8).collect()
    }

    #[test]
    fn round_trips_at_every_segment_boundary_and_the_backend_holds_ciphertext() {
        let mem = Arc::new(MemStorage::new());
        let e = enc(mem.clone());
        for n in [0, 1, SEGMENT - 1, SEGMENT, SEGMENT + 1, 3 * SEGMENT, 3 * SEGMENT + 17] {
            let d = data(n);
            e.put_object("o", &d).unwrap();
            let raw = mem.get_object("o").unwrap().unwrap();
            assert!(raw.starts_with(MAGIC));
            if n > 64 {
                assert!(!raw.windows(64).any(|w| w == &d[..64]), "plaintext visible at {n}");
            }
            assert_eq!(e.get_object("o").unwrap().unwrap(), d, "n={n}");
            let mut via_reader = Vec::new();
            e.get_object_reader("o").unwrap().unwrap().read_to_end(&mut via_reader).unwrap();
            assert_eq!(via_reader, d, "reader n={n}");
        }
    }

    #[test]
    fn streams_seal_on_the_fly_and_ranges_fetch_their_segments() {
        let mem = Arc::new(MemStorage::new());
        let e = enc(mem.clone());
        let d = data(5 * SEGMENT + 100);
        e.put_object_stream("s", &mut &d[..], Some(d.len() as u64)).unwrap();
        assert_eq!(e.get_object("s").unwrap().unwrap(), d);
        for (off, len) in [(0u64, 10u64), (SEGMENT as u64 - 5, 10), (2 * SEGMENT as u64, SEGMENT as u64), (5 * SEGMENT as u64 + 90, 50), (0, d.len() as u64)] {
            let got = e.get_object_range("s", off, len).unwrap().unwrap();
            let end = (off + len).min(d.len() as u64) as usize;
            assert_eq!(got, &d[off as usize..end], "range {off}+{len}");
        }
        assert!(e.get_object_range("missing", 0, 1).unwrap().is_none());
    }

    #[test]
    fn tampering_truncation_and_wrong_keys_fail() {
        let mem = Arc::new(MemStorage::new());
        let e = enc(mem.clone());
        let d = data(3 * SEGMENT);
        e.put_object("t", &d).unwrap();
        let raw = mem.get_object("t").unwrap().unwrap();
        // a flipped byte
        let mut bad = raw.clone();
        let at = bad.len() / 2;
        bad[at] ^= 1;
        mem.put_object("t", &bad).unwrap();
        assert!(e.get_object("t").is_err());
        // a dropped last segment (truncation at a segment boundary)
        let hl = raw.len() - 3 * (SEGMENT + TAG);
        mem.put_object("t", &raw[..hl + 2 * (SEGMENT + TAG)]).unwrap();
        assert!(e.get_object("t").is_err(), "truncation is detected");
        // another KEK
        mem.put_object("t", &raw).unwrap();
        let other = EncryptedStorage::new(Box::new(MemStorage::new()), Arc::new(StaticKeys::new("k1", [8u8; 32])));
        other.inner.put_object("t", &raw).unwrap();
        assert!(other.get_object("t").is_err());
        // plain bytes are no encrypted object
        mem.put_object("p", b"plain text").unwrap();
        assert!(e.get_object("p").unwrap_err().to_string().contains("AOENC1"));
    }

    #[test]
    fn an_old_kek_keeps_decrypting_after_rotation() {
        let inner = Arc::new(MemStorage::new());
        let raw = {
            let e = enc(inner.clone());
            e.put_object("r", b"before rotation").unwrap();
            inner.get_object("r").unwrap().unwrap()
        };
        let rotated = EncryptedStorage::new(Box::new(MemStorage::new()), Arc::new(StaticKeys::new("k2", [9u8; 32]).with_old("k1", [7u8; 32])));
        rotated.inner.put_object("r", &raw).unwrap();
        assert_eq!(rotated.get_object("r").unwrap().unwrap(), b"before rotation");
        rotated.put_object("n", b"after").unwrap();
        let n = rotated.inner.get_object("n").unwrap().unwrap();
        assert_eq!(&n[10..12], b"k2");
    }

    #[test]
    fn keks_parse_from_hex_or_base64() {
        assert_eq!(parse_kek(&"ab".repeat(32)).unwrap(), [0xab; 32]);
        assert_eq!(parse_kek("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=").unwrap(), [0; 32]);
        assert!(parse_kek("short").is_err());
        std::env::set_var("AO_TEST_KEK_CRYPT", "cd".repeat(32));
        let k = StaticKeys::from_reference("x", "env:AO_TEST_KEK_CRYPT").unwrap();
        std::env::remove_var("AO_TEST_KEK_CRYPT");
        assert_eq!(k.current(), "x");
        assert!(StaticKeys::from_reference("x", "env:AO_TEST_KEK_UNSET_CRYPT").is_err());
    }
}
