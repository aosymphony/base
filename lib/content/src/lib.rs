//! # content
//!
//! Content-addressed storage primitives for the AO-PACM archive layer.
//!
//! ## Concepts
//!
//! - **[`ContentKey`]** — a BLAKE3-derived 32-byte hash that identifies
//!   a unique blob of content. Two blobs with identical bytes always
//!   produce the same key, enabling deduplication across containers
//!   and across archive runs.
//! - **[`ContentSize`]** — exact byte count of the addressed content,
//!   carried alongside the key so consumers can pre-allocate buffers
//!   and verify length without re-hashing.
//! - **[`ContentRef`]** — a key + size pair, the canonical "pointer
//!   to content" used in container manifests and integrity trees.
//! - **[`ContentPath`]** — the on-disk / on-object-store path layout
//!   for a given key. Sharded into `ab/cd/abcd...` to keep directory
//!   entry counts manageable on POSIX filesystems and to give object
//!   stores reasonable prefix distribution.
//!
//! ## Hashing
//!
//! Content addressing uses **BLAKE3 by default**, selectable per package
//! via [`HashAlgo`] (option B): `Blake3` / `Sha256` / `Sha384` / `Sha512`.
//! The chosen algorithm is recorded in `package-metadata` and read back at
//! verify, so `ContentKey` is a variable-length digest (≤ 64 bytes).
//!
//! BLAKE3 is the default because:
//!
//! - It's faster than SHA-256/SHA-512 on modern CPUs (SIMD parallelism)
//! - Its tree-hash construction means partial verification of large
//!   files is cheap, which matters for the integrity layer in
//!   `merkle`
//! - 32-byte output is enough collision resistance for the AO-PACM
//!   threat model (deduplication and tamper detection, not
//!   cryptographic key derivation)
//! - It has a stable, well-specified format and a reference
//!   implementation in pure Rust
//!
//! The SHA-2 family is offered for FIPS/CNSA compliance and larger
//! collision/quantum margins on multi-decade archives, at a throughput and
//! key-size cost paid only when selected.
//!
//! ## Sharded path layout
//!
//! For a key with hex representation `abcd1234...`, the path is:
//!
//! ```text
//! ab/cd/abcd1234...
//! ```
//!
//! The two-level shard (4 hex chars = 65,536 top-level dirs × 256
//! second-level dirs each) keeps any single directory's entry count
//! bounded even at billions-of-blobs scale. This is the same layout
//! Git's loose object store uses, except wider.

#![forbid(unsafe_code)]

/// Forward binary-delta codec (#4). Lives here so both the pack and
/// unpack crates can use it (pure std; no content-specific deps).
pub mod bindiff;

use serde::{Deserialize, Serialize};
use std::fmt;

/// Default [`ContentKey`] length in bytes (BLAKE3 / SHA-256 output size).
///
/// Historically `ContentKey` was always 32 bytes; this remains the default
/// and the BLAKE3 length. Keys can now be **up to [`MAX_CONTENT_KEY_BYTES`]**
/// to carry larger digests (e.g. SHA-512) once a package selects a wider
/// `HashAlgo` (option B). The on-disk shape is the raw digest; the package's
/// recorded algorithm supplies the length.
pub const CONTENT_KEY_BYTES: usize = 32;

/// Largest supported [`ContentKey`] digest length (SHA-512 / SHA3-512).
pub const MAX_CONTENT_KEY_BYTES: usize = 64;

/// Length in hex characters of a default (32-byte) [`ContentKey`] string form.
pub const CONTENT_KEY_HEX_LEN: usize = CONTENT_KEY_BYTES * 2;

/// A content-addressing hash that identifies a unique blob of content.
///
/// `ContentKey` is the foundational identifier in the AO-PACM archive
/// layer. Two blobs with identical bytes produce identical keys,
/// regardless of when, where, or by whom they were hashed. This
/// enables deduplication across containers and across archive runs.
///
/// # Representation
///
/// A variable-length digest of 1..=[`MAX_CONTENT_KEY_BYTES`] bytes, stored
/// inline (the type stays `Copy`). Today's packages use 32-byte BLAKE3 by
/// default; wider digests are carried once a package selects a larger
/// `HashAlgo`. Equality/ordering/hashing are over the logical bytes.
///
/// Serializes to a lowercase hex string in JSON, and to the raw digest bytes
/// in MessagePack.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContentKey {
    len: u8,
    buf: [u8; MAX_CONTENT_KEY_BYTES],
}

impl ContentKey {
    /// Compute the content key for a byte slice (BLAKE3, 32 bytes — the
    /// default algorithm).
    pub fn from_bytes(data: &[u8]) -> Self {
        let hash = blake3::hash(data);
        Self::from_digest(hash.as_bytes())
    }

    /// Wrap a raw digest of any supported length (1..=[`MAX_CONTENT_KEY_BYTES`]).
    /// Panics if `bytes` is empty or longer than the maximum.
    pub fn from_digest(bytes: &[u8]) -> Self {
        assert!(
            !bytes.is_empty() && bytes.len() <= MAX_CONTENT_KEY_BYTES,
            "ContentKey digest length {} out of range 1..={}",
            bytes.len(),
            MAX_CONTENT_KEY_BYTES
        );
        let mut buf = [0u8; MAX_CONTENT_KEY_BYTES];
        buf[..bytes.len()].copy_from_slice(bytes);
        Self {
            len: bytes.len() as u8,
            buf,
        }
    }

    /// Construct from a 32-byte raw digest (the historical/default shape).
    pub fn from_raw(bytes: [u8; CONTENT_KEY_BYTES]) -> Self {
        Self::from_digest(&bytes)
    }

    /// The raw digest bytes (length is [`ContentKey::len`]).
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len as usize]
    }

    /// Digest length in bytes.
    pub fn len(&self) -> usize {
        self.len as usize
    }

    /// Whether the key is empty (never true for a constructed key).
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Copy the key into a fixed 32-byte array. Bridge for legacy 32-byte
    /// (BLAKE3/SHA-256) call sites — hashmap keys, fixed-width schema fields.
    /// Panics if the key is not 32 bytes.
    pub fn as_array32(&self) -> [u8; CONTENT_KEY_BYTES] {
        assert_eq!(
            self.len as usize, CONTENT_KEY_BYTES,
            "as_array32 on a {}-byte key",
            self.len
        );
        let mut a = [0u8; CONTENT_KEY_BYTES];
        a.copy_from_slice(&self.buf[..CONTENT_KEY_BYTES]);
        a
    }

    /// Convert to a lowercase hex string (2 chars per digest byte).
    pub fn to_hex(&self) -> String {
        let mut s = String::with_capacity(self.len as usize * 2);
        for byte in self.as_bytes() {
            use std::fmt::Write;
            let _ = write!(&mut s, "{:02x}", byte);
        }
        s
    }

    /// Parse from a hex string (case-insensitive). Returns `None` unless the
    /// input is an even number of hex chars encoding 1..=[`MAX_CONTENT_KEY_BYTES`]
    /// bytes.
    pub fn from_hex(s: &str) -> Option<Self> {
        if s.is_empty() || !s.len().is_multiple_of(2) || s.len() > MAX_CONTENT_KEY_BYTES * 2 {
            return None;
        }
        let n = s.len() / 2;
        let mut out = [0u8; MAX_CONTENT_KEY_BYTES];
        for (i, chunk) in s.as_bytes().chunks(2).enumerate() {
            let hi = hex_nibble(chunk[0])?;
            let lo = hex_nibble(chunk[1])?;
            out[i] = (hi << 4) | lo;
        }
        Some(Self::from_digest(&out[..n]))
    }

    /// The first two hex characters (used as the top-level shard
    /// directory in [`ContentPath`]).
    pub fn shard_top(&self) -> String {
        format!("{:02x}", self.buf[0])
    }

    /// The next two hex characters (used as the second-level shard
    /// directory in [`ContentPath`]).
    pub fn shard_mid(&self) -> String {
        format!("{:02x}", self.buf[1])
    }
}

/// The hash algorithm used to derive a package's [`ContentKey`]s.
///
/// One algorithm is chosen per package (recorded in `package-metadata`) so a
/// chain never silently mixes algorithms. `Blake3` is the default — fastest,
/// 32-byte. The SHA-2 family is offered for FIPS/CNSA compliance and longer
/// digests (option B). `digest_len` gives the resulting [`ContentKey`] length.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HashAlgo {
    /// BLAKE3, 32-byte — the fast default.
    #[default]
    Blake3,
    /// SHA-256 (FIPS 180-4), 32-byte.
    Sha256,
    /// SHA-384 (FIPS 180-4; CNSA up to TOP SECRET), 48-byte.
    Sha384,
    /// SHA-512 (FIPS 180-4), 64-byte.
    Sha512,
}

impl HashAlgo {
    /// The digest length, in bytes, this algorithm produces.
    pub fn digest_len(self) -> usize {
        match self {
            HashAlgo::Blake3 | HashAlgo::Sha256 => 32,
            HashAlgo::Sha384 => 48,
            HashAlgo::Sha512 => 64,
        }
    }

    /// Stable lowercase identifier (matches the serde form).
    pub fn name(self) -> &'static str {
        match self {
            HashAlgo::Blake3 => "blake3",
            HashAlgo::Sha256 => "sha256",
            HashAlgo::Sha384 => "sha384",
            HashAlgo::Sha512 => "sha512",
        }
    }

    /// One-shot: hash `data` and return its [`ContentKey`] under this algorithm.
    pub fn hash(self, data: &[u8]) -> ContentKey {
        use sha2::{Digest as _, Sha256, Sha384, Sha512};
        match self {
            HashAlgo::Blake3 => ContentKey::from_digest(blake3::hash(data).as_bytes()),
            HashAlgo::Sha256 => ContentKey::from_digest(&Sha256::digest(data)),
            HashAlgo::Sha384 => ContentKey::from_digest(&Sha384::digest(data)),
            HashAlgo::Sha512 => ContentKey::from_digest(&Sha512::digest(data)),
        }
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

impl fmt::Debug for ContentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentKey({})", self.to_hex())
    }
}

impl fmt::Display for ContentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for ContentKey {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        if ser.is_human_readable() {
            ser.serialize_str(&self.to_hex())
        } else {
            ser.serialize_bytes(self.as_bytes())
        }
    }
}

impl<'de> Deserialize<'de> for ContentKey {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = ContentKey;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a content-key digest (raw bytes) or its hex form")
            }
            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<ContentKey, E> {
                ContentKey::from_hex(s).ok_or_else(|| E::custom("invalid ContentKey hex"))
            }
            fn visit_bytes<E: serde::de::Error>(self, b: &[u8]) -> Result<ContentKey, E> {
                if b.is_empty() || b.len() > MAX_CONTENT_KEY_BYTES {
                    return Err(E::custom("ContentKey digest length out of range"));
                }
                Ok(ContentKey::from_digest(b))
            }
            fn visit_byte_buf<E: serde::de::Error>(self, b: Vec<u8>) -> Result<ContentKey, E> {
                self.visit_bytes(&b)
            }
        }
        if de.is_human_readable() {
            de.deserialize_str(V)
        } else {
            de.deserialize_bytes(V)
        }
    }
}

/// Exact byte count of an addressed blob.
///
/// Carried alongside [`ContentKey`] so consumers can pre-allocate
/// buffers, verify length without re-hashing, and detect truncated
/// reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContentSize(pub u64);

impl ContentSize {
    pub fn new(n: u64) -> Self {
        Self(n)
    }
    pub fn as_u64(&self) -> u64 {
        self.0
    }
}

impl fmt::Display for ContentSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A key + size pair, the canonical "pointer to content" used in
/// container manifests and integrity trees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContentRef {
    pub key: ContentKey,
    pub size: ContentSize,
}

impl ContentRef {
    pub fn new(key: ContentKey, size: ContentSize) -> Self {
        Self { key, size }
    }

    /// Compute a `ContentRef` for a byte slice in one shot.
    pub fn from_bytes(data: &[u8]) -> Self {
        Self {
            key: ContentKey::from_bytes(data),
            size: ContentSize(data.len() as u64),
        }
    }
}

/// On-disk / on-object-store path layout for a given content key.
///
/// Two-level sharding keeps any single directory's entry count
/// bounded. The path is `<shard_top>/<shard_mid>/<full_hex>`, e.g.
/// `ab/cd/abcd1234567890ef...`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentPath {
    pub shard_top: String,
    pub shard_mid: String,
    pub full_hex: String,
}

impl ContentPath {
    /// Build the path layout for a given key.
    pub fn for_key(key: &ContentKey) -> Self {
        let full = key.to_hex();
        Self {
            shard_top: full[..2].to_string(),
            shard_mid: full[2..4].to_string(),
            full_hex: full,
        }
    }

    /// Render as a POSIX path string with `/` separators.
    pub fn to_posix(&self) -> String {
        format!("{}/{}/{}", self.shard_top, self.shard_mid, self.full_hex)
    }

    /// Render as an object-store key with `/` separators (identical to
    /// POSIX form, kept distinct for clarity at call sites).
    pub fn to_object_key(&self) -> String {
        self.to_posix()
    }
}

/// Streaming hasher backends, one per [`HashAlgo`].
enum HasherInner {
    Blake3(Box<blake3::Hasher>),
    Sha256(sha2::Sha256),
    Sha384(sha2::Sha384),
    Sha512(sha2::Sha512),
}

/// Streaming hasher for large content. Compute the [`ContentKey`] of
/// data that doesn't fit in memory, under any [`HashAlgo`].
pub struct ContentHasher {
    inner: HasherInner,
    bytes_seen: u64,
}

impl ContentHasher {
    /// A streaming hasher using the default algorithm (BLAKE3).
    pub fn new() -> Self {
        Self::with_algo(HashAlgo::Blake3)
    }

    /// A streaming hasher for a specific [`HashAlgo`].
    pub fn with_algo(algo: HashAlgo) -> Self {
        let inner = match algo {
            HashAlgo::Blake3 => HasherInner::Blake3(Box::new(blake3::Hasher::new())),
            HashAlgo::Sha256 => HasherInner::Sha256(sha2::Sha256::default()),
            HashAlgo::Sha384 => HasherInner::Sha384(sha2::Sha384::default()),
            HashAlgo::Sha512 => HasherInner::Sha512(sha2::Sha512::default()),
        };
        Self {
            inner,
            bytes_seen: 0,
        }
    }

    pub fn update(&mut self, data: &[u8]) -> &mut Self {
        use sha2::Digest as _;
        match &mut self.inner {
            HasherInner::Blake3(h) => {
                h.update(data);
            }
            HasherInner::Sha256(h) => h.update(data),
            HasherInner::Sha384(h) => h.update(data),
            HasherInner::Sha512(h) => h.update(data),
        }
        self.bytes_seen += data.len() as u64;
        self
    }

    /// Finalise and return the content reference.
    pub fn finalize(self) -> ContentRef {
        use sha2::Digest as _;
        let key = match self.inner {
            HasherInner::Blake3(h) => ContentKey::from_digest(h.finalize().as_bytes()),
            HasherInner::Sha256(h) => ContentKey::from_digest(&h.finalize()),
            HasherInner::Sha384(h) => ContentKey::from_digest(&h.finalize()),
            HasherInner::Sha512(h) => ContentKey::from_digest(&h.finalize()),
        };
        ContentRef {
            key,
            size: ContentSize(self.bytes_seen),
        }
    }
}

impl Default for ContentHasher {
    fn default() -> Self {
        Self::new()
    }
}

/// A `Read` adapter that hashes bytes as they flow through.
///
/// Wraps an inner reader; every `read` call updates an internal
/// `ContentHasher` with the bytes returned. After the inner
/// reader is exhausted (or the caller stops reading), call
/// [`VerifyingReader::finalize`] to obtain the 32-byte BLAKE3
/// content key for everything that flowed through.
///
/// **Why this exists**: pass-3 streaming hands a `&mut dyn Read`
/// to a callback that writes into a tar/zip container. Without
/// this wrapper, the streaming path can't verify the file's
/// content_key matches what pass-2 recorded — the bytes are
/// gone after they're written. `VerifyingReader` tees through
/// the hasher so verification is possible without re-reading.
///
/// ```ignore
/// let mut verifier = VerifyingReader::new(&mut file);
/// container.add_section_streaming(name, size, &mut verifier)?;
/// let computed = verifier.finalize();
/// if computed != expected_key {
///     return Err(...);
/// }
/// ```
pub struct VerifyingReader<R: std::io::Read> {
    inner: R,
    hasher: ContentHasher,
}

impl<R: std::io::Read> VerifyingReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: ContentHasher::new(),
        }
    }

    /// Tee through a hasher for a specific [`HashAlgo`].
    pub fn with_algo(inner: R, algo: HashAlgo) -> Self {
        Self {
            inner,
            hasher: ContentHasher::with_algo(algo),
        }
    }

    /// Consume the reader and return the [`ContentKey`] (any digest length)
    /// for everything that flowed through.
    pub fn finalize_key(self) -> ContentKey {
        self.hasher.finalize().key
    }

    /// Consume the reader and return the 32-byte content key
    /// for everything that flowed through.
    ///
    /// **Note**: only bytes actually read by the consumer are
    /// hashed. If the consumer stopped reading early (e.g.,
    /// the wrapped writer hit an error), the returned key
    /// reflects only the partial content. Callers verifying
    /// against pass-2's full-file key should ensure the entire
    /// reader was consumed first.
    pub fn finalize(self) -> [u8; 32] {
        // Reuse ContentHasher's finalize, which returns a
        // ContentRef. We extract just the key bytes. (Default BLAKE3 =
        // 32 bytes; algorithm-parameterized hashing arrives in stage 2.)
        self.hasher.finalize().key.as_array32()
    }
}

impl<R: std::io::Read> std::io::Read for VerifyingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.hasher.update(&buf[..n]);
        }
        Ok(n)
    }
}

/// A `Write` adapter that hashes bytes as they flow through — the Write mirror of
/// [`VerifyingReader`]. Every `write` updates an internal [`ContentHasher`] with
/// the bytes the inner writer accepted; [`HashingWriter::finalize_key`] then
/// returns the content key for everything written. Lets a **streaming
/// reconstruct** (chunk reassembly / patch apply) verify the result against its
/// expected `content_ref` without holding the whole file or re-reading it.
pub struct HashingWriter<W: std::io::Write> {
    inner: W,
    hasher: ContentHasher,
}

impl<W: std::io::Write> HashingWriter<W> {
    pub fn new(inner: W) -> Self {
        Self { inner, hasher: ContentHasher::new() }
    }

    /// Tee through a hasher for a specific [`HashAlgo`].
    pub fn with_algo(inner: W, algo: HashAlgo) -> Self {
        Self { inner, hasher: ContentHasher::with_algo(algo) }
    }

    /// Consume the writer and return the [`ContentKey`] for everything written.
    /// Only bytes the inner writer accepted are hashed — `flush` the inner writer
    /// before calling this if it buffers.
    pub fn finalize_key(self) -> ContentKey {
        self.hasher.finalize().key
    }
}

impl<W: std::io::Write> std::io::Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        if n > 0 {
            self.hasher.update(&buf[..n]);
        }
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_has_known_blake3_hash() {
        // BLAKE3 of empty input is well-known
        let key = ContentKey::from_bytes(b"");
        assert_eq!(
            key.to_hex(),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );
    }

    #[test]
    fn simple_content_round_trip() {
        let data = b"hello, world";
        let key1 = ContentKey::from_bytes(data);
        let hex = key1.to_hex();
        let key2 = ContentKey::from_hex(&hex).unwrap();
        assert_eq!(key1, key2);
    }

    #[test]
    fn from_hex_length_rules() {
        // Odd-length hex is rejected.
        assert!(ContentKey::from_hex(&"a".repeat(63)).is_none());
        assert!(ContentKey::from_hex(&"a".repeat(65)).is_none());
        // Empty and over-max (> 64 bytes = 128 hex chars) are rejected.
        assert!(ContentKey::from_hex("").is_none());
        assert!(ContentKey::from_hex(&"a".repeat(130)).is_none());
        // Valid even lengths up to the max are accepted: the 32-byte default
        // (64 hex) and the 64-byte max (128 hex) — and any shorter digest.
        assert_eq!(ContentKey::from_hex(&"a".repeat(64)).unwrap().len(), 32);
        assert_eq!(ContentKey::from_hex(&"a".repeat(128)).unwrap().len(), 64);
        assert_eq!(ContentKey::from_hex("abcd").unwrap().len(), 2);
    }

    #[test]
    fn from_hex_rejects_non_hex_chars() {
        assert!(ContentKey::from_hex(&format!("{}gg", "a".repeat(62))).is_none());
        assert!(ContentKey::from_hex(&"x".repeat(64)).is_none());
    }

    #[test]
    fn from_hex_accepts_uppercase() {
        let lower = ContentKey::from_bytes(b"hello").to_hex();
        let upper = lower.to_uppercase();
        assert_eq!(
            ContentKey::from_hex(&lower).unwrap(),
            ContentKey::from_hex(&upper).unwrap()
        );
    }

    #[test]
    fn equality_is_byte_wise() {
        let a = ContentKey::from_bytes(b"hello");
        let b = ContentKey::from_bytes(b"hello");
        let c = ContentKey::from_bytes(b"world");
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn deduplication_works() {
        // The whole point of content addressing
        let key1 = ContentKey::from_bytes(b"identical");
        let key2 = ContentKey::from_bytes(b"identical");
        assert_eq!(key1, key2);
    }

    #[test]
    fn shard_top_and_mid() {
        let key = ContentKey::from_bytes(b"hello");
        let hex = key.to_hex();
        assert_eq!(key.shard_top(), &hex[..2]);
        assert_eq!(key.shard_mid(), &hex[2..4]);
    }

    #[test]
    fn content_path_layout() {
        let key = ContentKey::from_bytes(b"hello");
        let path = ContentPath::for_key(&key);
        let hex = key.to_hex();
        assert_eq!(path.shard_top, &hex[..2]);
        assert_eq!(path.shard_mid, &hex[2..4]);
        assert_eq!(path.full_hex, hex);
        assert_eq!(
            path.to_posix(),
            format!("{}/{}/{}", &hex[..2], &hex[2..4], hex)
        );
    }

    #[test]
    fn content_path_object_key_matches_posix() {
        let key = ContentKey::from_bytes(b"hello");
        let path = ContentPath::for_key(&key);
        assert_eq!(path.to_posix(), path.to_object_key());
    }

    #[test]
    fn content_size_basic() {
        let s = ContentSize::new(1024);
        assert_eq!(s.as_u64(), 1024);
        assert_eq!(format!("{}", s), "1024");
    }

    #[test]
    fn content_ref_from_bytes() {
        let data = b"hello, world";
        let r = ContentRef::from_bytes(data);
        assert_eq!(r.size.as_u64(), data.len() as u64);
        assert_eq!(r.key, ContentKey::from_bytes(data));
    }

    #[test]
    fn content_ref_serde_roundtrip_json() {
        let r = ContentRef::from_bytes(b"hello");
        let json = serde_json::to_string(&r).unwrap();
        let back: ContentRef = serde_json::from_str(&json).unwrap();
        assert_eq!(r, back);
    }

    #[test]
    fn content_key_json_uses_hex_string() {
        let k = ContentKey::from_bytes(b"hello");
        let json = serde_json::to_string(&k).unwrap();
        // Should be a JSON string (quoted hex), not an array of bytes
        assert!(json.starts_with('"'));
        assert!(json.ends_with('"'));
        assert_eq!(json.len(), CONTENT_KEY_HEX_LEN + 2);
    }

    #[test]
    fn streaming_hasher_matches_one_shot() {
        let data: Vec<u8> = (0..1024u32).flat_map(|i| i.to_le_bytes()).collect();
        let one_shot = ContentRef::from_bytes(&data);
        let mut h = ContentHasher::new();
        // Update in odd-sized chunks to verify accumulation
        for chunk in data.chunks(37) {
            h.update(chunk);
        }
        let streamed = h.finalize();
        assert_eq!(one_shot, streamed);
    }

    #[test]
    fn streaming_hasher_zero_input() {
        let h = ContentHasher::new();
        let r = h.finalize();
        assert_eq!(r.size.as_u64(), 0);
        assert_eq!(r.key, ContentKey::from_bytes(b""));
    }

    #[test]
    fn streaming_hasher_chained_updates() {
        let mut h = ContentHasher::new();
        h.update(b"hello, ").update(b"world");
        let r = h.finalize();
        assert_eq!(r, ContentRef::from_bytes(b"hello, world"));
    }

    #[test]
    fn debug_format_includes_hex() {
        let k = ContentKey::from_bytes(b"x");
        let dbg = format!("{:?}", k);
        assert!(dbg.starts_with("ContentKey("));
        assert!(dbg.ends_with(')'));
    }

    // ── VerifyingReader tests ───────────────────────────────────

    #[test]
    fn verifying_reader_passes_bytes_through_unchanged() {
        // The wrapper is transparent on read — the consumer
        // sees identical bytes to the unwrapped reader.
        let payload = b"the quick brown fox";
        let mut src = &payload[..];
        let mut verifier = VerifyingReader::new(&mut src);
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut verifier, &mut buf).unwrap();
        assert_eq!(buf, payload);
    }

    #[test]
    fn verifying_reader_finalizes_to_blake3_of_consumed_bytes() {
        let payload = b"hello world";
        let mut src = &payload[..];
        let mut verifier = VerifyingReader::new(&mut src);
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut verifier, &mut buf).unwrap();

        let computed = verifier.finalize();
        let expected = ContentKey::from_bytes(payload).as_array32();
        assert_eq!(
            computed, expected,
            "VerifyingReader must produce same hash as ContentKey::from_bytes for the same bytes"
        );
    }

    #[test]
    fn verifying_reader_handles_chunked_reads() {
        // Verify the streaming hash equals the one-shot hash
        // even when the consumer reads in awkward chunk sizes.
        let payload: Vec<u8> = (0..200_000).map(|i| (i % 256) as u8).collect();
        let mut src: &[u8] = &payload;
        let mut verifier = VerifyingReader::new(&mut src);
        let mut buf = vec![0u8; 7]; // intentionally weird chunk size
        loop {
            let n = std::io::Read::read(&mut verifier, &mut buf).unwrap();
            if n == 0 {
                break;
            }
        }
        let computed = verifier.finalize();
        let expected = ContentKey::from_bytes(&payload).as_array32();
        assert_eq!(
            computed, expected,
            "chunked reads must produce same hash as one-shot"
        );
    }

    #[test]
    fn verifying_reader_empty_input_yields_empty_hash() {
        let empty: &[u8] = b"";
        let mut src = empty;
        let mut verifier = VerifyingReader::new(&mut src);
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut verifier, &mut buf).unwrap();
        let computed = verifier.finalize();
        let expected = ContentKey::from_bytes(b"").as_array32();
        assert_eq!(computed, expected);
    }

    #[test]
    fn verifying_reader_partial_consumption_reflects_only_consumed_bytes() {
        // If the consumer reads only part of the data, the
        // hash reflects only what was read. Documented
        // behavior; callers verifying full-file keys must
        // consume the full reader first.
        let payload = b"abcdefghij";
        let mut src: &[u8] = payload;
        let mut verifier = VerifyingReader::new(&mut src);
        let mut buf = vec![0u8; 5];
        let n = std::io::Read::read(&mut verifier, &mut buf).unwrap();
        assert_eq!(n, 5);
        let computed = verifier.finalize();
        let partial = ContentKey::from_bytes(&payload[..5]).as_array32();
        assert_eq!(
            computed, partial,
            "partial-consumption hash matches the prefix bytes"
        );
    }

    // ── HashAlgo (option B) ───────────────────────────────────────────

    #[test]
    fn hash_algo_digest_lengths() {
        let data = b"the quick brown fox";
        for (algo, len) in [
            (HashAlgo::Blake3, 32),
            (HashAlgo::Sha256, 32),
            (HashAlgo::Sha384, 48),
            (HashAlgo::Sha512, 64),
        ] {
            assert_eq!(algo.digest_len(), len);
            assert_eq!(algo.hash(data).len(), len, "{}", algo.name());
        }
    }

    #[test]
    fn hash_algo_default_is_blake3_and_matches_from_bytes() {
        assert_eq!(HashAlgo::default(), HashAlgo::Blake3);
        let data = b"content bytes";
        assert_eq!(HashAlgo::Blake3.hash(data), ContentKey::from_bytes(data));
    }

    #[test]
    fn streaming_matches_one_shot_per_algo() {
        let data: Vec<u8> = (0..5000u32).flat_map(|i| i.to_le_bytes()).collect();
        for algo in [
            HashAlgo::Blake3,
            HashAlgo::Sha256,
            HashAlgo::Sha384,
            HashAlgo::Sha512,
        ] {
            let mut h = ContentHasher::with_algo(algo);
            h.update(&data[..1000]);
            h.update(&data[1000..]);
            assert_eq!(h.finalize().key, algo.hash(&data), "{}", algo.name());
        }
    }

    #[test]
    fn sha256_known_answer() {
        // SHA-256("abc") — FIPS 180-4 worked example.
        assert_eq!(
            HashAlgo::Sha256.hash(b"abc").to_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn distinct_algos_distinct_keys() {
        let data = b"same input";
        let b3 = HashAlgo::Blake3.hash(data);
        let s256 = HashAlgo::Sha256.hash(data);
        // Both 32 bytes but different algorithms → different digests.
        assert_eq!(b3.len(), s256.len());
        assert_ne!(b3, s256);
    }
}
