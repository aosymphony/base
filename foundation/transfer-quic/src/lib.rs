//! # transfer-quic — Parallel chunked file transfer over QUIC
//!
//! High-performance transport using QUIC (via `quinn` + `rustls`)
//! for large file transfers between AO endpoints. Shared by both
//! `ao_mft` (managed file transfer) and `ao_pct` (data migration).
//!
//! ## Why QUIC
//!
//! | Property | TCP (SFTP/FTPS) | QUIC (transfer-quic) |
//! |----------|----------------|------------------------|
//! | Encryption | Layered (SSH/TLS) | Built-in TLS 1.3 |
//! | Multiplexing | One stream | N parallel streams |
//! | Head-of-line blocking | Yes | No (per-stream) |
//! | Connection setup | 2-3 RTT | 1 RTT (0-RTT resume) |
//! | Congestion control | TCP (Reno/CUBIC) | QUIC (BBR-capable) |
//! | NAT traversal | Poor | Better (UDP) |
//!
//! ## Transfer protocol
//!
//! ```text
//! Sender                           Receiver
//! ──────                           ────────
//! 1. QUIC connect + TLS 1.3 handshake
//! 2. Open control stream (stream 0)
//! 3. Send TransferManifest (JSON):
//!    - file list, sizes, checksums
//!    - chunk size, parallelism
//! 4. Receiver ACKs manifest
//! 5. For each file:
//!    a. Open N parallel data streams
//!    b. Each stream sends chunks:
//!       [chunk_index: u64][data: bytes]
//!    c. Receiver reassembles + verifies SHA-256
//! 6. Close with TransferReport
//! ```
//!
//! ## Configuration
//!
//! - `chunk_size`: default 4 MB (tunable 256 KB – 64 MB)
//! - `parallel_streams`: default 8 (tunable 1 – 64)
//! - `compression`: optional zstd per-chunk (via compress)
//! - `encryption`: TLS 1.3 built into QUIC (no extra layer needed)

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use std::collections::BTreeMap;

// ─── Configuration ──────────────────────────────────────────────

/// QUIC transfer configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuicTransferConfig {
    /// Chunk size in bytes (default 4 MB).
    #[serde(default = "default_chunk_size")]
    pub chunk_size: usize,
    /// Number of parallel QUIC streams per file (default 8).
    #[serde(default = "default_parallel")]
    pub parallel_streams: usize,
    /// Compress chunks before sending (zstd).
    #[serde(default)]
    pub compress: bool,
    /// Compression level (1-22 for zstd).
    #[serde(default = "default_compress_level")]
    pub compress_level: i32,
    /// Verify SHA-256 checksum after reassembly.
    #[serde(default = "default_true")]
    pub verify_checksum: bool,
    /// Maximum transfer rate in bytes/sec (0 = unlimited).
    #[serde(default)]
    pub rate_limit_bytes_per_sec: u64,
    /// Connection idle timeout in seconds.
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_secs: u64,
    /// Enable 0-RTT connection resumption.
    #[serde(default = "default_true")]
    pub zero_rtt: bool,
}

fn default_chunk_size() -> usize { 4 * 1024 * 1024 } // 4 MB
fn default_parallel() -> usize { 8 }
fn default_compress_level() -> i32 { 3 }
fn default_true() -> bool { true }
fn default_idle_timeout() -> u64 { 30 }

impl Default for QuicTransferConfig {
    fn default() -> Self {
        Self {
            chunk_size: default_chunk_size(),
            parallel_streams: default_parallel(),
            compress: false,
            compress_level: default_compress_level(),
            verify_checksum: true,
            rate_limit_bytes_per_sec: 0,
            idle_timeout_secs: default_idle_timeout(),
            zero_rtt: true,
        }
    }
}

// ─── Server / client configuration ─────────────────────────────

/// QUIC server (receiver) configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuicServerConfig {
    /// Listen address (e.g. "0.0.0.0:4433").
    #[serde(default = "default_server_addr")]
    pub listen_addr: String,
    /// TLS certificate PEM path.
    pub cert_path: String,
    /// TLS private key PEM path.
    pub key_path: String,
    /// Staging directory for incoming files.
    pub staging_dir: String,
    /// Transfer tuning.
    #[serde(default)]
    pub transfer: QuicTransferConfig,
}

fn default_server_addr() -> String { "0.0.0.0:4433".into() }

/// QUIC client (sender) configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuicClientConfig {
    /// Remote server address (e.g. "transfer.example.com:4433").
    pub server_addr: String,
    /// Server name for TLS verification.
    pub server_name: String,
    /// Optional CA certificate for server verification.
    #[serde(default)]
    pub ca_cert_path: Option<String>,
    /// Skip server certificate verification (testing only).
    #[serde(default)]
    pub insecure_skip_verify: bool,
    /// Transfer tuning.
    #[serde(default)]
    pub transfer: QuicTransferConfig,
}

// ─── Transfer manifest ──────────────────────────────────────────

/// Sent on the control stream to describe what's being transferred.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferManifest {
    /// Unique transfer ID.
    pub transfer_id: String,
    /// Files to transfer.
    pub files: Vec<FileEntry>,
    /// Chunk size used for this transfer.
    pub chunk_size: usize,
    /// Number of parallel streams.
    pub parallel_streams: usize,
    /// Whether chunks are compressed.
    pub compressed: bool,
    /// Metadata.
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

/// A file in the transfer manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    /// Relative path (e.g. "data/report.csv").
    pub path: String,
    /// File size in bytes.
    pub size: u64,
    /// Number of chunks.
    pub chunk_count: u64,
    /// SHA-256 of the complete file.
    pub sha256: String,
    /// Per-chunk checksums (optional, for resumption).
    #[serde(default)]
    pub chunk_checksums: Vec<String>,
}

/// Wire format for a chunk header (sent before chunk data on each stream).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkHeader {
    /// Index of the file in the manifest.
    pub file_index: u32,
    /// Chunk index within the file.
    pub chunk_index: u64,
    /// Uncompressed size of this chunk.
    pub size: u32,
    /// Compressed size (if compression enabled, else same as size).
    pub compressed_size: u32,
}

// ─── Transfer report ────────────────────────────────────────────

/// Sent on the control stream after all chunks are transferred.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferReport {
    pub transfer_id: String,
    pub status: TransferOutcome,
    pub files_transferred: usize,
    pub bytes_transferred: u64,
    pub bytes_on_wire: u64,
    pub duration_ms: u64,
    pub throughput_mbps: f64,
    #[serde(default)]
    pub failed_files: Vec<FailedFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferOutcome {
    Success,
    PartialSuccess,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailedFile {
    pub path: String,
    pub error: String,
}

// ─── Errors ─────────────────────────────────────────────────────

#[derive(Debug, Error)]
pub enum QuicTransferError {
    #[error("connection failed: {0}")]
    ConnectionFailed(String),
    #[error("TLS error: {0}")]
    Tls(String),
    #[error("stream error: {0}")]
    StreamError(String),
    #[error("checksum mismatch: file={file}, expected={expected}, got={got}")]
    ChecksumMismatch { file: String, expected: String, got: String },
    #[error("manifest error: {0}")]
    ManifestError(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("timeout: {0}")]
    Timeout(String),
}

pub type QuicResult<T> = Result<T, QuicTransferError>;

// ─── Utility functions ──────────────────────────────────────────

/// Compute SHA-256 of a byte slice.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    format!("{:x}", hasher.finalize())
}

/// Compute SHA-256 of a file.
pub fn sha256_file(path: &str) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Build a manifest for a list of local files.
pub fn build_manifest(
    transfer_id: &str,
    files: &[(&str, &str)], // (local_path, relative_path)
    config: &QuicTransferConfig,
) -> QuicResult<TransferManifest> {
    let mut entries = Vec::with_capacity(files.len());

    for (local_path, rel_path) in files {
        let metadata = std::fs::metadata(local_path)?;
        let size = metadata.len();
        let chunk_count = size.div_ceil(config.chunk_size as u64);
        let sha256 = sha256_file(local_path)?;

        entries.push(FileEntry {
            path: rel_path.to_string(),
            size,
            chunk_count,
            sha256,
            chunk_checksums: Vec::new(), // computed during transfer
        });
    }

    Ok(TransferManifest {
        transfer_id: transfer_id.to_string(),
        files: entries,
        chunk_size: config.chunk_size,
        parallel_streams: config.parallel_streams,
        compressed: config.compress,
        metadata: BTreeMap::new(),
    })
}

/// Generate a self-signed certificate for testing.
pub fn generate_self_signed_cert() -> QuicResult<(Vec<u8>, Vec<u8>)> {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()])
        .map_err(|e| QuicTransferError::Tls(format!("cert generation: {e}")))?;
    let cert_der = cert.cert.der().to_vec();
    let key_der = cert.key_pair.serialize_der();
    Ok((cert_der, key_der))
}

/// Compress a chunk if compression is enabled.
pub fn maybe_compress(data: &[u8], config: &QuicTransferConfig) -> QuicResult<Vec<u8>> {
    if !config.compress {
        return Ok(data.to_vec());
    }
    let compress_config = foundation_compress::CompressConfig {
        algorithm: foundation_compress::Algorithm::Zstd,
        level: config.compress_level,
    };
    foundation_compress::compress(data, &compress_config)
        .map_err(|e| QuicTransferError::StreamError(format!("compress: {e}")))
}

/// Decompress a chunk if it was compressed.
pub fn maybe_decompress(data: &[u8], compressed: bool) -> QuicResult<Vec<u8>> {
    if !compressed {
        return Ok(data.to_vec());
    }
    foundation_compress::decompress(data, foundation_compress::Algorithm::Zstd)
        .map_err(|e| QuicTransferError::StreamError(format!("decompress: {e}")))
}

// ─── Server stub ────────────────────────────────────────────────

/// Start a QUIC transfer server (receiver).
///
/// The server:
/// 1. Listens for incoming QUIC connections
/// 2. Reads the manifest from the control stream (stream 0)
/// 3. Accepts N parallel data streams
/// 4. Reassembles chunks into files in `staging_dir`
/// 5. Verifies SHA-256 checksums
/// 6. Sends a TransferReport back on the control stream
pub async fn serve(_config: QuicServerConfig) -> QuicResult<()> {
    // TODO: implement QUIC server
    //
    // let server_config = quinn::ServerConfig::with_single_cert(certs, key)?;
    // let endpoint = quinn::Endpoint::server(server_config, addr)?;
    // while let Some(connecting) = endpoint.accept().await {
    //     let connection = connecting.await?;
    //     // read manifest from control stream
    //     // spawn chunk receiver tasks per data stream
    //     // reassemble + verify + report
    // }
    tracing::info!("QUIC transfer server (stub)");
    Ok(())
}

// ─── Client stub ────────────────────────────────────────────────

/// Send files over QUIC to a remote server.
///
/// The client:
/// 1. Connects to the server via QUIC
/// 2. Sends TransferManifest on the control stream
/// 3. Opens N parallel data streams
/// 4. Sends chunks round-robin across streams
/// 5. Reads TransferReport from the control stream
pub async fn send(
    _config: QuicClientConfig,
    _manifest: TransferManifest,
    _file_paths: &[&str],
) -> QuicResult<TransferReport> {
    // TODO: implement QUIC client
    //
    // let mut endpoint = quinn::Endpoint::client("0.0.0.0:0".parse()?)?;
    // endpoint.set_default_client_config(client_config);
    // let connection = endpoint.connect(server_addr, server_name)?.await?;
    // let (mut send, mut recv) = connection.open_bi().await?; // control stream
    // send manifest as JSON
    // for each file, for each chunk:
    //     pick a stream (round-robin)
    //     send ChunkHeader + chunk data
    // read TransferReport from control stream
    tracing::info!("QUIC transfer client (stub)");
    Ok(TransferReport {
        transfer_id: String::new(),
        status: TransferOutcome::Success,
        files_transferred: 0,
        bytes_transferred: 0,
        bytes_on_wire: 0,
        duration_ms: 0,
        throughput_mbps: 0.0,
        failed_files: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults() {
        let cfg = QuicTransferConfig::default();
        assert_eq!(cfg.chunk_size, 4 * 1024 * 1024);
        assert_eq!(cfg.parallel_streams, 8);
        assert!(cfg.verify_checksum);
        assert!(cfg.zero_rtt);
    }

    #[test]
    fn config_serializes() {
        let cfg = QuicTransferConfig::default();
        let json = serde_json::to_string_pretty(&cfg).unwrap();
        let back: QuicTransferConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.chunk_size, cfg.chunk_size);
    }

    #[test]
    fn sha256_hex_works() {
        let hash = sha256_hex(b"hello world");
        assert_eq!(hash, "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9");
    }

    #[test]
    fn sha256_file_works() {
        let tmp = std::env::temp_dir().join("ao-quic-test-sha256.txt");
        std::fs::write(&tmp, b"test content for sha256").unwrap();
        let hash = sha256_file(tmp.to_str().unwrap()).unwrap();
        assert!(!hash.is_empty());
        assert_eq!(hash.len(), 64); // hex-encoded SHA-256 = 64 chars
        std::fs::remove_file(&tmp).unwrap();
    }

    #[test]
    fn build_manifest_works() {
        let tmp = std::env::temp_dir().join("ao-quic-test-manifest.bin");
        std::fs::write(&tmp, vec![0u8; 10_000_000]).unwrap(); // 10 MB
        let cfg = QuicTransferConfig { chunk_size: 4 * 1024 * 1024, ..Default::default() };
        let manifest = build_manifest(
            "tx-001",
            &[(tmp.to_str().unwrap(), "data/test.bin")],
            &cfg,
        ).unwrap();
        assert_eq!(manifest.transfer_id, "tx-001");
        assert_eq!(manifest.files.len(), 1);
        assert_eq!(manifest.files[0].size, 10_000_000);
        assert_eq!(manifest.files[0].chunk_count, 3); // ceil(10M / 4M)
        assert_eq!(manifest.files[0].sha256.len(), 64);
        std::fs::remove_file(&tmp).unwrap();
    }

    #[test]
    fn generate_self_signed_cert_works() {
        let (cert, key) = generate_self_signed_cert().unwrap();
        assert!(!cert.is_empty());
        assert!(!key.is_empty());
    }

    #[test]
    fn compress_decompress_roundtrip() {
        let data = vec![42u8; 100_000];
        let cfg = QuicTransferConfig { compress: true, compress_level: 3, ..Default::default() };
        let compressed = maybe_compress(&data, &cfg).unwrap();
        assert!(compressed.len() < data.len());
        let decompressed = maybe_decompress(&compressed, true).unwrap();
        assert_eq!(decompressed, data);
    }

    #[test]
    fn no_compress_passthrough() {
        let data = b"small data";
        let cfg = QuicTransferConfig::default(); // compress = false
        let result = maybe_compress(data, &cfg).unwrap();
        assert_eq!(result, data);
    }

    #[test]
    fn transfer_report_serializes() {
        let report = TransferReport {
            transfer_id: "tx-001".into(),
            status: TransferOutcome::Success,
            files_transferred: 5,
            bytes_transferred: 50_000_000,
            bytes_on_wire: 35_000_000,
            duration_ms: 1200,
            throughput_mbps: 333.3,
            failed_files: Vec::new(),
        };
        let json = serde_json::to_string(&report).unwrap();
        let back: TransferReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back.files_transferred, 5);
        assert_eq!(back.status, TransferOutcome::Success);
    }
}
