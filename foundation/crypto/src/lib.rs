//! # crypto — Encryption and key management
//!
//! Provides symmetric encryption for backup data, archive
//! containers, and configuration secrets. Used by ao_prt
//! (backup/archive encryption) and ao_obs (secret storage).
//!
//! ## Cipher suites
//!
//! | Cipher | Use case | Performance |
//! |--------|----------|-------------|
//! | AES-256-GCM | Default for backup data | Hardware-accelerated (AES-NI) |
//! | ChaCha20-Poly1305 | Fallback (no AES-NI) | Software-only, constant-time |
//!
//! ## Key management model
//!
//! ```text
//! Master Key (from KMS / passphrase / HSM)
//!     │
//!     ├──→ derives Data Encryption Key (DEK) per backup job
//!     │        │
//!     │        └──→ encrypts backup data (AES-256-GCM)
//!     │
//!     └──→ wraps DEK as Encrypted DEK (envelope encryption)
//!              │
//!              └──→ stored alongside the encrypted data
//! ```
//!
//! ## Envelope encryption
//!
//! Every encrypted backup stores:
//! 1. The encrypted data (AES-256-GCM ciphertext + nonce + tag)
//! 2. The DEK encrypted with the master key (envelope)
//! 3. Key metadata (algorithm, key ID, creation time)
//!
//! To decrypt: unwrap the DEK with the master key, then
//! decrypt the data with the DEK. The master key never
//! touches the data directly.

#![forbid(unsafe_code)]

use aes_gcm::{
    aead::{Aead, KeyInit, OsRng},
    Aes256Gcm, Nonce,
};
use chacha20poly1305::ChaCha20Poly1305;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroize;

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("encryption failed: {0}")]
    EncryptionFailed(String),
    #[error("decryption failed: {0}")]
    DecryptionFailed(String),
    #[error("key derivation failed: {0}")]
    KeyDerivationFailed(String),
    #[error("invalid key length: expected {expected}, got {got}")]
    InvalidKeyLength { expected: usize, got: usize },
    #[error("unsupported cipher: {0}")]
    UnsupportedCipher(String),
}

pub type CryptoResult<T> = Result<T, CryptoError>;

/// Supported cipher algorithms.
///
/// Built-in variants cover the two AEAD ciphers AO ships native
/// implementations for (AES-256-GCM and ChaCha20-Poly1305). Government
/// / regulated deployments often need additional suites: post-
/// quantum variants (Kyber-AES hybrid), FIPS-validated HSM-backed
/// implementations, vendor-specific Suite-B+. Operators add these via
/// `Custom(String)`; the runtime crypto provider supplies the actual
/// AEAD implementation keyed by the string id.
/// `#[non_exhaustive]` so future built-ins are additive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CipherAlgorithm {
    /// AES-256-GCM — hardware-accelerated on modern CPUs.
    #[default]
    Aes256Gcm,
    /// ChaCha20-Poly1305 — constant-time, no hardware dependency.
    ChaCha20Poly1305,
    /// Deployment-defined cipher (e.g. `kyber_aes_hybrid`,
    /// `hsm_aes_256_gcm`, `suite_b_plus_v2`).
    Custom(String),
}

impl CipherAlgorithm {
    /// Stable string id (matches serde-snake-case for built-ins,
    /// passes through verbatim for `Custom`).
    pub fn id(&self) -> String {
        match self {
            Self::Aes256Gcm => "aes256_gcm".into(),
            Self::ChaCha20Poly1305 => "cha_cha20_poly1305".into(),
            Self::Custom(s) => s.clone(),
        }
    }
}

/// A 256-bit symmetric key. Zeroized on drop.
#[derive(Clone, Zeroize)]
#[zeroize(drop)]
pub struct SymmetricKey {
    bytes: [u8; 32],
}

impl SymmetricKey {
    /// Generate a random 256-bit key.
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        Self { bytes }
    }

    /// Create from raw bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self { bytes }
    }

    /// Derive a key from a passphrase using SHA-256.
    /// For production, use PBKDF2 or Argon2 instead.
    pub fn from_passphrase(passphrase: &str) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(passphrase.as_bytes());
        let result = hasher.finalize();
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&result);
        Self { bytes }
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.bytes
    }
}

impl std::fmt::Debug for SymmetricKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SymmetricKey(***)")
    }
}

/// Encrypted data with metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedPayload {
    /// The cipher used.
    pub algorithm: CipherAlgorithm,
    /// 12-byte nonce (base64-encoded in JSON).
    pub nonce: Vec<u8>,
    /// Ciphertext + authentication tag.
    pub ciphertext: Vec<u8>,
}

/// Envelope-encrypted key (DEK wrapped by master key).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WrappedKey {
    /// The cipher used to wrap the DEK.
    pub algorithm: CipherAlgorithm,
    /// Key identifier (for key rotation tracking).
    pub key_id: String,
    /// The encrypted DEK.
    pub encrypted_dek: EncryptedPayload,
}

// ─── Encrypt / Decrypt ──────────────────────────────────────────

/// Encrypt plaintext with a symmetric key.
pub fn encrypt(
    plaintext: &[u8],
    key: &SymmetricKey,
    algorithm: CipherAlgorithm,
) -> CryptoResult<EncryptedPayload> {
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = match &algorithm {
        CipherAlgorithm::Aes256Gcm => {
            let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
                .map_err(|e| CryptoError::EncryptionFailed(e.to_string()))?;
            cipher
                .encrypt(nonce, plaintext)
                .map_err(|e| CryptoError::EncryptionFailed(e.to_string()))?
        }
        CipherAlgorithm::ChaCha20Poly1305 => {
            let cipher = ChaCha20Poly1305::new_from_slice(key.as_bytes())
                .map_err(|e| CryptoError::EncryptionFailed(e.to_string()))?;
            cipher
                .encrypt(chacha20poly1305::aead::generic_array::GenericArray::from_slice(&nonce_bytes), plaintext)
                .map_err(|e| CryptoError::EncryptionFailed(e.to_string()))?
        }
        // Operator-defined ciphers require the deployment to supply
        // its own AEAD provider — this crate doesn't ship the cipher.
        CipherAlgorithm::Custom(id) => {
            return Err(CryptoError::UnsupportedCipher(id.clone()));
        }
    };

    Ok(EncryptedPayload {
        algorithm,
        nonce: nonce_bytes.to_vec(),
        ciphertext,
    })
}

/// Decrypt ciphertext with a symmetric key.
pub fn decrypt(
    payload: &EncryptedPayload,
    key: &SymmetricKey,
) -> CryptoResult<Vec<u8>> {
    let nonce = Nonce::from_slice(&payload.nonce);

    match &payload.algorithm {
        CipherAlgorithm::Aes256Gcm => {
            let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
                .map_err(|e| CryptoError::DecryptionFailed(e.to_string()))?;
            cipher
                .decrypt(nonce, payload.ciphertext.as_ref())
                .map_err(|e| CryptoError::DecryptionFailed(e.to_string()))
        }
        CipherAlgorithm::ChaCha20Poly1305 => {
            let cipher = ChaCha20Poly1305::new_from_slice(key.as_bytes())
                .map_err(|e| CryptoError::DecryptionFailed(e.to_string()))?;
            cipher
                .decrypt(
                    chacha20poly1305::aead::generic_array::GenericArray::from_slice(&payload.nonce),
                    payload.ciphertext.as_ref(),
                )
                .map_err(|e| CryptoError::DecryptionFailed(e.to_string()))
        }
        CipherAlgorithm::Custom(id) => Err(CryptoError::UnsupportedCipher(id.clone())),
    }
}

// ─── Envelope encryption ────────────────────────────────────────

/// Generate a DEK, encrypt data with it, wrap the DEK with
/// the master key. Returns (encrypted_data, wrapped_dek).
pub fn envelope_encrypt(
    plaintext: &[u8],
    master_key: &SymmetricKey,
    key_id: &str,
    algorithm: CipherAlgorithm,
) -> CryptoResult<(EncryptedPayload, WrappedKey)> {
    // Generate a random DEK
    let dek = SymmetricKey::generate();

    // Encrypt data with DEK
    let encrypted_data = encrypt(plaintext, &dek, algorithm.clone())?;

    // Wrap DEK with master key
    let encrypted_dek = encrypt(dek.as_bytes(), master_key, algorithm.clone())?;
    let wrapped = WrappedKey {
        algorithm,
        key_id: key_id.to_string(),
        encrypted_dek,
    };

    Ok((encrypted_data, wrapped))
}

/// Unwrap the DEK with the master key, then decrypt the data.
pub fn envelope_decrypt(
    encrypted_data: &EncryptedPayload,
    wrapped_key: &WrappedKey,
    master_key: &SymmetricKey,
) -> CryptoResult<Vec<u8>> {
    // Unwrap DEK
    let dek_bytes = decrypt(&wrapped_key.encrypted_dek, master_key)?;
    if dek_bytes.len() != 32 {
        return Err(CryptoError::InvalidKeyLength {
            expected: 32,
            got: dek_bytes.len(),
        });
    }
    let mut key_arr = [0u8; 32];
    key_arr.copy_from_slice(&dek_bytes);
    let dek = SymmetricKey::from_bytes(key_arr);

    // Decrypt data with DEK
    decrypt(encrypted_data, &dek)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes256_gcm_round_trip() {
        let key = SymmetricKey::generate();
        let plaintext = b"hello, world - this is a backup block";
        let encrypted = encrypt(plaintext, &key, CipherAlgorithm::Aes256Gcm).unwrap();
        let decrypted = decrypt(&encrypted, &key).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn chacha20_round_trip() {
        let key = SymmetricKey::generate();
        let plaintext = b"chacha20 test data";
        let encrypted = encrypt(plaintext, &key, CipherAlgorithm::ChaCha20Poly1305).unwrap();
        let decrypted = decrypt(&encrypted, &key).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn wrong_key_fails() {
        let key1 = SymmetricKey::generate();
        let key2 = SymmetricKey::generate();
        let encrypted = encrypt(b"secret", &key1, CipherAlgorithm::Aes256Gcm).unwrap();
        assert!(decrypt(&encrypted, &key2).is_err());
    }

    #[test]
    fn envelope_encryption_round_trip() {
        let master = SymmetricKey::from_passphrase("master-key-2026");
        let plaintext = b"sensitive backup data that must be encrypted at rest";
        let (encrypted, wrapped) =
            envelope_encrypt(plaintext, &master, "key-001", CipherAlgorithm::Aes256Gcm)
                .unwrap();
        let decrypted = envelope_decrypt(&encrypted, &wrapped, &master).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn envelope_wrong_master_fails() {
        let master1 = SymmetricKey::from_passphrase("correct");
        let master2 = SymmetricKey::from_passphrase("wrong");
        let (encrypted, wrapped) =
            envelope_encrypt(b"data", &master1, "k1", CipherAlgorithm::Aes256Gcm).unwrap();
        assert!(envelope_decrypt(&encrypted, &wrapped, &master2).is_err());
    }

    #[test]
    fn key_debug_redacts() {
        let key = SymmetricKey::generate();
        let debug = format!("{:?}", key);
        assert_eq!(debug, "SymmetricKey(***)");
        assert!(!debug.contains("0x"));
    }

    #[test]
    fn passphrase_key_is_deterministic() {
        let k1 = SymmetricKey::from_passphrase("same-passphrase");
        let k2 = SymmetricKey::from_passphrase("same-passphrase");
        assert_eq!(k1.as_bytes(), k2.as_bytes());
    }

    #[test]
    fn encrypted_payload_serializes() {
        let key = SymmetricKey::generate();
        let encrypted = encrypt(b"test", &key, CipherAlgorithm::Aes256Gcm).unwrap();
        let json = serde_json::to_string(&encrypted).unwrap();
        let back: EncryptedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(back.algorithm, CipherAlgorithm::Aes256Gcm);
        let decrypted = decrypt(&back, &key).unwrap();
        assert_eq!(decrypted, b"test");
    }
}
