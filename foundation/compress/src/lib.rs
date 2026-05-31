//! # compress — Compression library
//!
//! Provides streaming compression/decompression for backup data,
//! archive containers, and network transfer.
//!
//! ## Algorithm selection
//!
//! | Algorithm | Ratio | Speed | Use case |
//! |-----------|-------|-------|----------|
//! | zstd | Best (3-5×) | Fast | Default for backup data + archives |
//! | lz4 | Good (2-3×) | Fastest | Network transfer, real-time streams |
//! | gzip | Good (3-4×) | Moderate | Compatibility (tar.gz, HTTP) |
//!
//! ## Compression levels
//!
//! zstd supports levels 1-22 (default: 3 for speed, 19 for archival).
//! Higher levels trade CPU time for better compression ratio.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CompressError {
    #[error("compression failed: {0}")]
    CompressionFailed(String),
    #[error("decompression failed: {0}")]
    DecompressionFailed(String),
    #[error("unsupported algorithm: {0}")]
    UnsupportedAlgorithm(String),
}

pub type CompressResult<T> = Result<T, CompressError>;

/// Supported compression algorithms.
///
/// Built-in variants cover what the platform ships native codec
/// support for. Specialised deployments add proprietary codecs
/// (tuned variants, vendor-specific implementations) via
/// `Custom(String)` — the operator's runtime supplies the
/// encode/decode implementation keyed by the string id.
/// `#[non_exhaustive]` so future built-ins are additive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Algorithm {
    /// Zstandard — best ratio/speed tradeoff. Default.
    #[default]
    Zstd,
    /// LZ4 — fastest, for real-time use cases.
    Lz4,
    /// Gzip — compatibility with standard tools.
    Gzip,
    /// No compression (passthrough).
    None,
    /// Deployment-defined codec (e.g. `lzma`, `brotli`,
    /// `vendor_proprietary_v3`).
    Custom(String),
}

impl Algorithm {
    /// Stable string id (matches serde-snake-case for built-ins,
    /// passes through verbatim for `Custom`).
    pub fn id(&self) -> String {
        match self {
            Self::Zstd => "zstd".into(),
            Self::Lz4 => "lz4".into(),
            Self::Gzip => "gzip".into(),
            Self::None => "none".into(),
            Self::Custom(s) => s.clone(),
        }
    }
}

/// Compression configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompressConfig {
    pub algorithm: Algorithm,
    /// Compression level (1-22 for zstd, 1-9 for gzip, ignored for lz4).
    #[serde(default = "default_level")]
    pub level: i32,
}

fn default_level() -> i32 { 3 }

impl Default for CompressConfig {
    fn default() -> Self {
        Self {
            algorithm: Algorithm::Zstd,
            level: default_level(),
        }
    }
}

/// Compress a byte buffer.
pub fn compress(data: &[u8], config: &CompressConfig) -> CompressResult<Vec<u8>> {
    match &config.algorithm {
        Algorithm::Zstd => {
            zstd::encode_all(std::io::Cursor::new(data), config.level)
                .map_err(|e| CompressError::CompressionFailed(e.to_string()))
        }
        Algorithm::Lz4 => {
            Ok(lz4_flex::compress_prepend_size(data))
        }
        Algorithm::Gzip => {
            use flate2::write::GzEncoder;
            use flate2::Compression;
            use std::io::Write;
            let mut encoder = GzEncoder::new(Vec::new(), Compression::new(config.level as u32));
            encoder.write_all(data)
                .map_err(|e| CompressError::CompressionFailed(e.to_string()))?;
            encoder.finish()
                .map_err(|e| CompressError::CompressionFailed(e.to_string()))
        }
        Algorithm::None => Ok(data.to_vec()),
        // Operator-defined codecs require the deployment to supply
        // its own runtime — this crate doesn't ship the codec.
        Algorithm::Custom(id) => Err(CompressError::UnsupportedAlgorithm(id.clone())),
    }
}

/// Decompress a byte buffer.
pub fn decompress(data: &[u8], algorithm: Algorithm) -> CompressResult<Vec<u8>> {
    match &algorithm {
        Algorithm::Zstd => {
            zstd::decode_all(std::io::Cursor::new(data))
                .map_err(|e| CompressError::DecompressionFailed(e.to_string()))
        }
        Algorithm::Lz4 => {
            lz4_flex::decompress_size_prepended(data)
                .map_err(|e| CompressError::DecompressionFailed(e.to_string()))
        }
        Algorithm::Gzip => {
            use flate2::read::GzDecoder;
            use std::io::Read;
            let mut decoder = GzDecoder::new(data);
            let mut result = Vec::new();
            decoder.read_to_end(&mut result)
                .map_err(|e| CompressError::DecompressionFailed(e.to_string()))?;
            Ok(result)
        }
        Algorithm::None => Ok(data.to_vec()),
        Algorithm::Custom(id) => Err(CompressError::UnsupportedAlgorithm(id.clone())),
    }
}

/// Compute compression ratio (original / compressed).
pub fn ratio(original_size: usize, compressed_size: usize) -> f64 {
    if compressed_size == 0 { return 0.0; }
    original_size as f64 / compressed_size as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_DATA: &[u8] = b"The quick brown fox jumps over the lazy dog. \
        This sentence is repeated to give the compressor something to work with. \
        The quick brown fox jumps over the lazy dog. \
        This sentence is repeated to give the compressor something to work with. \
        The quick brown fox jumps over the lazy dog.";

    #[test]
    fn zstd_round_trip() {
        let config = CompressConfig { algorithm: Algorithm::Zstd, level: 3 };
        let compressed = compress(TEST_DATA, &config).unwrap();
        assert!(compressed.len() < TEST_DATA.len());
        let decompressed = decompress(&compressed, Algorithm::Zstd).unwrap();
        assert_eq!(decompressed, TEST_DATA);
    }

    #[test]
    fn lz4_round_trip() {
        let config = CompressConfig { algorithm: Algorithm::Lz4, level: 0 };
        let compressed = compress(TEST_DATA, &config).unwrap();
        let decompressed = decompress(&compressed, Algorithm::Lz4).unwrap();
        assert_eq!(decompressed, TEST_DATA);
    }

    #[test]
    fn gzip_round_trip() {
        let config = CompressConfig { algorithm: Algorithm::Gzip, level: 6 };
        let compressed = compress(TEST_DATA, &config).unwrap();
        assert!(compressed.len() < TEST_DATA.len());
        let decompressed = decompress(&compressed, Algorithm::Gzip).unwrap();
        assert_eq!(decompressed, TEST_DATA);
    }

    #[test]
    fn none_passthrough() {
        let config = CompressConfig { algorithm: Algorithm::None, level: 0 };
        let compressed = compress(TEST_DATA, &config).unwrap();
        assert_eq!(compressed, TEST_DATA);
        let decompressed = decompress(&compressed, Algorithm::None).unwrap();
        assert_eq!(decompressed, TEST_DATA);
    }

    #[test]
    fn zstd_ratio_is_positive() {
        let config = CompressConfig::default();
        let compressed = compress(TEST_DATA, &config).unwrap();
        let r = ratio(TEST_DATA.len(), compressed.len());
        assert!(r > 1.0, "expected compression, got ratio {r}");
    }

    #[test]
    fn high_zstd_level_compresses_better() {
        let low = compress(TEST_DATA, &CompressConfig { algorithm: Algorithm::Zstd, level: 1 }).unwrap();
        let high = compress(TEST_DATA, &CompressConfig { algorithm: Algorithm::Zstd, level: 19 }).unwrap();
        assert!(high.len() <= low.len(), "level 19 should be <= level 1");
    }
}
