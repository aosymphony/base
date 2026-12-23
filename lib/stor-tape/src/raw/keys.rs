//! LTO HARDWARE ENCRYPTION KEYS — which key a pool writes with, where a
//! key comes from, and the drive seam that sets it.
//!
//! An LTO drive (LTO-4 and later) encrypts in hardware (AES-256-GCM); AO
//! hands it the key and a KEY DESCRIPTOR (the KAD, stored in clear on the
//! tape with every encrypted record, so a later read knows which key it
//! needs). AO never stores a key: the definitions file names a SECRET
//! REFERENCE per KAD (`vault:openbao/kv/ao/tape#k2026a`, `env:NAME`,
//! `file:/abs/path`, … — fndn_prim's one resolution path, so AO's access
//! policy and audit apply), resolved when a drive needs the key.
//!
//! The file: `$AO_TAPE_KEYS`, else `$AO_HOME/config/tape/keys.yaml`:
//!
//! ```yaml
//! keys:
//!   k2026a:                                   # the KAD (1–32 of A-Z a-z 0-9 . _ -)
//!     ref: vault:openbao/kv/ao/tape#k2026a    # 64 hex digits (or 32 raw bytes)
//!   k2025:
//!     ref: vault:openbao/kv/ao/tape#k2025
//!     retired: true                           # read only: nothing is written with it
//! pools:
//!   lib0/daily: k2026a                        # <library>/<pool>: the key new data gets
//! ```
//!
//! The rules ([`super::store::RawTapeStore`] keeps them):
//!
//! - A cartridge is written with ONE key: the pool's key when its label is
//!   written; appends to it use the same key.
//! - KEY ROTATION: a pool given a new key starts its next blank cartridge
//!   with it; a cartridge written with the old key takes no more appends
//!   (it counts as full) and stays readable while its key is defined.
//! - A RETIRED key reads, never writes; a pool that names one is refused.
//! - A read loads the key the record's KAD names; a cartridge without a
//!   KAD is read in clear.
//!
//! The drive seam is [`super::drive::TapeDrive::set_encryption`] and
//! [`super::drive::TapeDrive::record_kad`]: the file-backed emulation keeps
//! the KAD beside each tape file and refuses a read without the right key;
//! the `st(4)` drive sets the key with `stenc` (2.x) through SCSI SECURITY
//! PROTOCOL OUT. The emulation is no cipher of record — it scrambles the
//! payload so a test can tell an encrypted tape file from a clear one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::TapeError;

/// The longest KAD (an LTO drive's unauthenticated key descriptor).
pub const KAD_MAX: usize = 32;

/// Whether `kad` is a valid key descriptor.
pub fn valid_kad(kad: &str) -> bool {
    !kad.is_empty() && kad.len() <= KAD_MAX && kad.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// A 256-bit key and its descriptor. `Debug` shows the KAD and a
/// fingerprint, never the key.
#[derive(Clone, PartialEq, Eq)]
pub struct TapeKey {
    kad: String,
    key: [u8; 32],
}

impl std::fmt::Debug for TapeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TapeKey").field("kad", &self.kad).field("fingerprint", &self.fingerprint()).finish()
    }
}

impl TapeKey {
    pub fn new(kad: &str, key: [u8; 32]) -> Result<Self, String> {
        if !valid_kad(kad) {
            return Err(format!("key descriptor {kad:?}: 1–{KAD_MAX} of A-Z a-z 0-9 . _ -"));
        }
        Ok(TapeKey { kad: kad.to_string(), key })
    }

    /// The key from its secret's value: 64 hex digits (whitespace around
    /// them ignored) or exactly 32 raw bytes.
    pub fn from_secret(kad: &str, value: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(value).ok().map(str::trim);
        let key: [u8; 32] = match text {
            Some(t) if t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit()) => {
                let mut k = [0u8; 32];
                for (i, b) in k.iter_mut().enumerate() {
                    *b = u8::from_str_radix(&t[2 * i..2 * i + 2], 16).map_err(|e| e.to_string())?;
                }
                k
            }
            _ if value.len() == 32 => value.try_into().expect("32 bytes"),
            _ => return Err(format!("key {kad}: the secret is neither 64 hex digits nor 32 bytes")),
        };
        Self::new(kad, key)
    }

    pub fn kad(&self) -> &str {
        &self.kad
    }

    /// 16 hex digits that tell two keys apart without showing either.
    pub fn fingerprint(&self) -> String {
        let d = Sha256::new().chain_update(b"ao-tape-key-fingerprint\0").chain_update(self.key).finalize();
        d[..8].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The key as 64 hex digits — for the drive control tool's key file only.
    pub(crate) fn hex(&self) -> String {
        self.key.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The emulation's keystream over `buf`, which sits at byte `offset` of
    /// tape file `file` (XOR: the same call scrambles and unscrambles).
    pub(crate) fn emulate_xor(&self, file: u64, offset: u64, buf: &mut [u8]) {
        let mut block = u64::MAX;
        let mut ks = [0u8; 32];
        for (i, b) in buf.iter_mut().enumerate() {
            let at = offset + i as u64;
            if at / 32 != block {
                block = at / 32;
                ks.copy_from_slice(&Sha256::new().chain_update(self.key).chain_update(file.to_le_bytes()).chain_update(block.to_le_bytes()).finalize());
            }
            *b ^= ks[(at % 32) as usize];
        }
    }
}

/// One key of the definitions file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyDef {
    /// The secret reference the key is read from (never the key).
    #[serde(rename = "ref")]
    pub secret_ref: String,
    /// Read only: nothing new is written with it.
    #[serde(default)]
    pub retired: bool,
}

/// The definitions file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapeKeyDefs {
    #[serde(default)]
    pub keys: BTreeMap<String, KeyDef>,
    /// `<library>/<pool>` → the KAD new data of the pool is written with.
    #[serde(default)]
    pub pools: BTreeMap<String, String>,
}

impl TapeKeyDefs {
    /// `$AO_TAPE_KEYS`, else `$AO_HOME/config/tape/keys.yaml`.
    pub fn path() -> PathBuf {
        if let Some(p) = std::env::var_os("AO_TAPE_KEYS").filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
        fndn_prim::place::ao_home(&|k| std::env::var(k).ok()).join("config").join("tape").join("keys.yaml")
    }

    /// Parse and check: every KAD valid, every reference a reference (a
    /// plain value is refused), every pool naming a defined, unretired key.
    pub fn parse(text: &str) -> Result<Self, String> {
        let defs: TapeKeyDefs = serde_yaml::from_str(text).map_err(|e| format!("tape key definitions: {e}"))?;
        defs.check()?;
        Ok(defs)
    }

    pub fn check(&self) -> Result<(), String> {
        for (kad, d) in &self.keys {
            if !valid_kad(kad) {
                return Err(format!("key descriptor {kad:?}: 1–{KAD_MAX} of A-Z a-z 0-9 . _ -"));
            }
            fndn_prim::secret::SecretRef::parse(&d.secret_ref).map_err(|e| format!("key {kad}: {e}"))?;
        }
        for (pool, kad) in &self.pools {
            match self.keys.get(kad) {
                None => return Err(format!("pool {pool}: key {kad} is not defined under keys")),
                Some(d) if d.retired => return Err(format!("pool {pool}: key {kad} is retired — it reads, it writes nothing; name a new key")),
                Some(_) => {}
            }
        }
        Ok(())
    }

    pub fn load_from(path: &Path) -> Result<Self, TapeError> {
        let text = std::fs::read_to_string(path).map_err(|e| TapeError::Catalog { path: path.display().to_string(), msg: e.to_string() })?;
        Self::parse(&text).map_err(|msg| TapeError::Catalog { path: path.display().to_string(), msg })
    }
}

/// Resolves a secret reference to its value (the seam for tests).
pub type KeyResolver = Box<dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync>;

/// The keys of this host: the definitions and the resolver, each key
/// resolved once per process.
pub struct TapeKeys {
    defs: TapeKeyDefs,
    resolve: KeyResolver,
    cache: Mutex<BTreeMap<String, TapeKey>>,
}

impl std::fmt::Debug for TapeKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TapeKeys").field("defs", &self.defs).finish_non_exhaustive()
    }
}

impl TapeKeys {
    /// The keys with the fleet's resolver (fndn_prim::secret).
    pub fn new(defs: TapeKeyDefs) -> Self {
        Self::with_resolver(
            defs,
            Box::new(|r| {
                let reference = fndn_prim::secret::SecretRef::parse(r).map_err(|e| e.to_string())?;
                reference.resolve("base", "a tape encryption key").map(|s| s.expose().to_vec()).map_err(|e| e.to_string())
            }),
        )
    }

    pub fn with_resolver(defs: TapeKeyDefs, resolve: KeyResolver) -> Self {
        TapeKeys { defs, resolve, cache: Mutex::new(BTreeMap::new()) }
    }

    /// The host's definitions file ([`TapeKeyDefs::path`]); `None` when it
    /// does not exist (no pool of this host is encrypted).
    pub fn load_default() -> Result<Option<Self>, TapeError> {
        let p = TapeKeyDefs::path();
        if !p.exists() {
            return Ok(None);
        }
        Ok(Some(Self::new(TapeKeyDefs::load_from(&p)?)))
    }

    pub fn defs(&self) -> &TapeKeyDefs {
        &self.defs
    }

    /// The KAD new data of `library/pool` is written with (`None`: clear).
    pub fn write_kad(&self, library: &str, pool: &str) -> Option<&str> {
        self.defs.pools.get(&format!("{library}/{pool}")).map(String::as_str)
    }

    /// The key a record with descriptor `kad` is read with.
    pub fn key(&self, kad: &str) -> Result<TapeKey, String> {
        if let Some(k) = self.cache.lock().unwrap().get(kad) {
            return Ok(k.clone());
        }
        let def = self.defs.keys.get(kad).ok_or_else(|| format!("key {kad} is not defined in the tape key definitions — the cartridge cannot be read without it"))?;
        let value = (self.resolve)(&def.secret_ref).map_err(|e| format!("key {kad}: {e}"))?;
        let key = TapeKey::from_secret(kad, &value)?;
        self.cache.lock().unwrap().insert(kad.to_string(), key.clone());
        Ok(key)
    }

    /// The key new data of `library/pool` is written with.
    pub fn write_key(&self, library: &str, pool: &str) -> Result<Option<TapeKey>, String> {
        match self.write_kad(library, pool) {
            None => Ok(None),
            Some(kad) => {
                if self.defs.keys.get(kad).is_some_and(|d| d.retired) {
                    return Err(format!("pool {library}/{pool}: key {kad} is retired"));
                }
                self.key(kad).map(Some)
            }
        }
    }
}

/// `stenc` (2.x): the command lines that set and clear a drive's key, and
/// the parse of its status — the `st(4)` drive's encryption control.
pub mod stenc {
    /// `stenc -f <dev> -e on -d on -k <key file> -a 1 --ckod`: encrypt and
    /// decrypt with the key in the file; the drive forgets it when the
    /// cartridge is unloaded.
    pub fn on_args(dev: &str, key_file: &str) -> Vec<String> {
        ["-f", dev, "-e", "on", "-d", "on", "-k", key_file, "-a", "1", "--ckod"].iter().map(|s| s.to_string()).collect()
    }

    /// `stenc -f <dev> -e off -d off`.
    pub fn off_args(dev: &str) -> Vec<String> {
        ["-f", dev, "-e", "off", "-d", "off"].iter().map(|s| s.to_string()).collect()
    }

    /// `stenc -f <dev>`: the status.
    pub fn status_args(dev: &str) -> Vec<String> {
        vec!["-f".into(), dev.into()]
    }

    /// The key file: the key in hex, then the key descriptor.
    pub fn key_file(key: &super::TapeKey) -> String {
        format!("{}\n{}\n", key.hex(), key.kad())
    }

    /// The KAD of the next block from the status (`Key descriptor: k1`,
    /// `Drive Key Desc.(uKAD): k1`, `uKAD: k1`); `None` when it names none.
    pub fn parse_kad(status: &str) -> Option<String> {
        status.lines().find_map(|l| {
            let lower = l.to_ascii_lowercase();
            if !(lower.contains("ukad") || lower.contains("key descriptor") || lower.contains("key desc")) {
                return None;
            }
            let v = l.split_once(':')?.1.trim();
            super::valid_kad(v).then(|| v.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    fn defs() -> TapeKeyDefs {
        TapeKeyDefs::parse(
            "keys:\n  k2026a:\n    ref: env:AO_TEST_TAPE_K1\n  k2025:\n    ref: vault:openbao/kv/ao/tape#k2025\n    retired: true\npools:\n  lib0/daily: k2026a\n",
        )
        .unwrap()
    }

    fn keys() -> TapeKeys {
        TapeKeys::with_resolver(
            defs(),
            Box::new(|r| match r {
                "env:AO_TEST_TAPE_K1" => Ok(HEX.as_bytes().to_vec()),
                "vault:openbao/kv/ao/tape#k2025" => Ok(vec![7u8; 32]),
                other => Err(format!("{other}: refused")),
            }),
        )
    }

    #[test]
    fn a_key_never_shows_in_debug() {
        let k = TapeKey::from_secret("k1", HEX.as_bytes()).unwrap();
        let shown = format!("{k:?}");
        assert!(shown.contains("k1") && shown.contains("fingerprint"), "{shown}");
        assert!(!shown.contains("0102030405"), "{shown}");
        assert_eq!(k.fingerprint().len(), 16);
        assert_ne!(k.fingerprint(), TapeKey::new("k1", [9u8; 32]).unwrap().fingerprint());
    }

    #[test]
    fn a_secret_is_hex_or_raw_bytes_and_nothing_else() {
        assert_eq!(TapeKey::from_secret("k", format!("  {HEX}\n").as_bytes()).unwrap().hex(), HEX);
        assert_eq!(TapeKey::from_secret("k", &[1u8; 32]).unwrap().hex(), "01".repeat(32));
        assert!(TapeKey::from_secret("k", b"too short").is_err());
        assert!(TapeKey::from_secret("k", &HEX.as_bytes()[..62]).is_err());
        assert!(TapeKey::new("", [0; 32]).is_err());
        assert!(TapeKey::new(&"x".repeat(33), [0; 32]).is_err());
        assert!(TapeKey::new("bad kad", [0; 32]).is_err());
    }

    #[test]
    fn the_definitions_are_checked() {
        assert!(TapeKeyDefs::parse("keys:\n  k1:\n    ref: 00112233\n").unwrap_err().contains("k1"), "a plain key in the file is refused");
        assert!(TapeKeyDefs::parse("keys:\n  k1:\n    ref: env:K\npools:\n  l/p: k9\n").unwrap_err().contains("not defined"));
        assert!(TapeKeyDefs::parse("keys:\n  k1:\n    ref: env:K\n    retired: true\npools:\n  l/p: k1\n").unwrap_err().contains("retired"));
        assert!(TapeKeyDefs::parse("keys:\n  k1:\n    ref: env:K\n    key: 00\n").is_err(), "unknown fields refused");
        assert!(TapeKeyDefs::parse("keys:\n  'a b':\n    ref: env:K\n").is_err());
    }

    #[test]
    fn a_pool_writes_with_its_key_and_reads_any_defined_one() {
        let k = keys();
        assert_eq!(k.write_kad("lib0", "daily"), Some("k2026a"));
        assert_eq!(k.write_key("lib0", "daily").unwrap().unwrap().hex(), HEX);
        assert!(k.write_key("lib0", "other").unwrap().is_none(), "a pool without a key is written in clear");
        assert_eq!(k.key("k2025").unwrap().hex(), "07".repeat(32), "a retired key still reads");
        assert!(k.key("k1999").unwrap_err().contains("not defined"));
    }

    #[test]
    fn a_resolver_failure_names_the_key_not_a_value() {
        let k = TapeKeys::with_resolver(defs(), Box::new(|_| Err("refused by policy".into())));
        let e = k.key("k2026a").unwrap_err();
        assert!(e.contains("k2026a") && e.contains("refused by policy"), "{e}");
    }

    #[test]
    fn the_fleet_resolver_reads_an_env_reference() {
        std::env::set_var("AO_TEST_TAPE_KEY_FLEET", HEX);
        let d = TapeKeyDefs::parse("keys:\n  kf:\n    ref: env:AO_TEST_TAPE_KEY_FLEET\n").unwrap();
        assert_eq!(TapeKeys::new(d).key("kf").unwrap().hex(), HEX);
    }

    #[test]
    fn the_emulation_keystream_round_trips_at_any_offset() {
        let k = TapeKey::new("k", [3u8; 32]).unwrap();
        let clear: Vec<u8> = (0..200u8).collect();
        let mut all = clear.clone();
        k.emulate_xor(4, 0, &mut all);
        assert_ne!(all, clear);
        // unscrambled in two pieces from where each sits
        let (a, b) = all.split_at_mut(77);
        k.emulate_xor(4, 0, a);
        k.emulate_xor(4, 77, b);
        assert_eq!(all, clear);
        let mut other = clear.clone();
        k.emulate_xor(5, 0, &mut other);
        assert_ne!(other[..32], {
            let mut x = clear.clone();
            k.emulate_xor(4, 0, &mut x);
            x
        }[..32], "another tape file, another stream");
    }

    #[test]
    fn stenc_command_lines_and_status() {
        let k = TapeKey::from_secret("k2026a", HEX.as_bytes()).unwrap();
        assert_eq!(stenc::on_args("/dev/nst0", "/run/k").join(" "), "-f /dev/nst0 -e on -d on -k /run/k -a 1 --ckod");
        assert_eq!(stenc::off_args("/dev/nst0").join(" "), "-f /dev/nst0 -e off -d off");
        assert_eq!(stenc::key_file(&k), format!("{HEX}\nk2026a\n"));
        assert_eq!(stenc::parse_kad("Status for /dev/nst0\nReading: Decrypting (AES-256-GCM-128)\nKey descriptor: k2026a\n").as_deref(), Some("k2026a"));
        assert_eq!(stenc::parse_kad("Drive Output: Encrypting\nDrive Key Desc.(uKAD): k9\n").as_deref(), Some("k9"));
        assert_eq!(stenc::parse_kad("Drive Output: Not Encrypting\n"), None);
    }
}
