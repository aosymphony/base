//! # ao-ai-ndmp — Network Data Management Protocol client
//!
//! NDMP is the standard protocol for backing up NAS/filer storage
//! systems without routing data through the backup server. The filer
//! itself reads its own disks and streams directly to the backup
//! media (tape or disk target), with the backup server only
//! orchestrating the session.
//!
//! ## Why NDMP matters
//!
//! ```text
//! Without NDMP (agent-based):          With NDMP:
//!
//! NAS ──NFS/CIFS──► Backup server     NAS ──NDMP──► Tape/Disk
//!                   ──► Tape           (direct, no network bottleneck)
//!
//! Problem: all data crosses network   Solution: data path is local
//! ```
//!
//! ## NDMP versions
//!
//! | Version | Status | Key features |
//! |---------|--------|-------------|
//! | NDMP v2 | Legacy | Basic backup/restore |
//! | NDMP v3 | Common | 3-way backup, DAR (Direct Access Recovery) |
//! | NDMP v4 | Current | Extensions, improved error handling |
//! | NDMP v5 | Draft | Cluster-aware (never widely adopted) |
//!
//! ## Supported NAS platforms
//!
//! | Vendor | Platform | NDMP support |
//! |--------|----------|-------------|
//! | NetApp | ONTAP | v3, v4 — primary use case |
//! | Dell EMC | Isilon/PowerScale | v3, v4 |
//! | Dell EMC | Unity/VNX | v3, v4 |
//! | Hitachi | HNAS | v3, v4 |
//! | Huawei | OceanStor | v3, v4 |
//! | QNAP | QTS | v3 |
//! | Synology | DSM | v3 (limited) |
//!
//! ## NDMP session lifecycle
//!
//! ```text
//! 1. CONNECT (TCP port 10000)
//! 2. NDMP_CONNECT_OPEN → version negotiation
//! 3. NDMP_CONNECT_CLIENT_AUTH → MD5 challenge-response
//! 4. NDMP_CONFIG_GET_SERVER_INFO → discover filer capabilities
//! 5. NDMP_CONFIG_GET_FS_INFO → list filesystems
//! 6. NDMP_DATA_START_BACKUP → start backup (dump/tar/vendor)
//! 7. NDMP_MOVER_* → manage data movement to tape/disk
//! 8. NDMP_DATA_GET_STATE → poll for completion
//! 9. NDMP_CONNECT_CLOSE → disconnect
//! ```
//!
//! ## Backup types via NDMP
//!
//! | Type | NDMP env var | Description |
//! |------|-------------|-------------|
//! | dump | `TYPE=dump` | UNIX dump format (NetApp default) |
//! | tar | `TYPE=tar` | POSIX tar format |
//! | smtape | `TYPE=smtape` | NetApp SnapMirror-to-tape (block-level) |
//! | zfs_send | `TYPE=zfs_send` | ZFS send stream |

#![forbid(unsafe_code)]

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use thiserror::Error;

// ─── Errors ─────────────────────────────────────────────────────

#[derive(Debug, Error)]
pub enum NdmpError {
    #[error("connection failed: {0}")]
    ConnectionFailed(String),
    #[error("authentication failed: {0}")]
    AuthFailed(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("backup failed: {0}")]
    BackupFailed(String),
    #[error("restore failed: {0}")]
    RestoreFailed(String),
    #[error("unsupported version: {0}")]
    UnsupportedVersion(u32),
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("timeout: {0}")]
    Timeout(String),
}

pub type NdmpResult<T> = Result<T, NdmpError>;

// ─── NDMP protocol constants ────────────────────────────────────

/// NDMP default TCP port.
pub const NDMP_PORT: u16 = 10000;

/// NDMP protocol versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum NdmpVersion {
    V2 = 2,
    V3 = 3,
    V4 = 4,
}

/// NDMP message types (subset — most important ones).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u32)]
pub enum NdmpMessage {
    ConnectOpen = 0x900,
    ConnectClientAuth = 0x901,
    ConnectClose = 0x902,
    ConnectServerAuth = 0x903,
    ConfigGetHostInfo = 0x100,
    ConfigGetConnectionType = 0x102,
    ConfigGetAuthAttr = 0x103,
    ConfigGetServerInfo = 0x108,
    ConfigGetFsInfo = 0x105,
    ConfigGetTapeInfo = 0x104,
    ScsiOpen = 0x200,
    ScsiClose = 0x201,
    TapeOpen = 0x300,
    TapeClose = 0x301,
    DataStartBackup = 0x401,
    DataStartRecover = 0x402,
    DataAbort = 0x403,
    DataGetState = 0x404,
    DataGetEnv = 0x406,
    DataStop = 0x407,
    MoverListen = 0x501,
    MoverContinue = 0x502,
    MoverAbort = 0x503,
    MoverStop = 0x504,
    MoverSetWindow = 0x505,
    MoverRead = 0x506,
    MoverClose = 0x507,
    MoverSetRecordSize = 0x508,
    MoverConnect = 0x509,
    MoverGetState = 0x50A,
}

/// NDMP authentication type.
///
/// Built-in variants cover the three schemes in the NDMPv4 base spec
/// (RFC 2010-style). Vendors and SASL-extended deployments may add
/// custom auth (MD5-Sess, Kerberos, GSSAPI, vendor-tokens) via
/// `Custom(String)`. `#[non_exhaustive]` so future spec additions
/// are additive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NdmpAuthType {
    None,
    Text,
    Md5,
    /// Deployment- or vendor-defined auth scheme (e.g.
    /// `kerberos`, `sasl_md5_sess`, `vendor_token_v2`).
    Custom(String),
}

impl NdmpAuthType {
    pub fn id(&self) -> String {
        match self {
            Self::None => "none".into(),
            Self::Text => "text".into(),
            Self::Md5 => "md5".into(),
            Self::Custom(s) => s.clone(),
        }
    }
}

/// NDMP data operation state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataState {
    Idle,
    Active,
    Halted,
    Connected,
    Listen,
}

/// NDMP mover state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoverState {
    Idle,
    Listen,
    Active,
    Paused,
    Halted,
}

/// NDMP mover mode (data direction).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoverMode {
    Read,
    Write,
}

/// NDMP connection type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionType {
    /// Local: data path stays on the filer (fastest).
    Local,
    /// TCP: data streams over network to backup server.
    Tcp,
    /// IPC: inter-process on same host.
    Ipc,
}

// ─── Configuration ──────────────────────────────────────────────

/// NDMP connection configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NdmpConfig {
    /// NAS/filer hostname or IP.
    pub host: String,
    /// NDMP port (default 10000).
    #[serde(default = "default_port")]
    pub port: u16,
    /// NDMP username (typically "root" or "backup").
    pub username: String,
    /// NDMP password.
    #[serde(skip_serializing)]
    pub password: String,
    /// Authentication type.
    #[serde(default = "default_auth")]
    pub auth_type: NdmpAuthType,
    /// Preferred NDMP version.
    #[serde(default = "default_version")]
    pub version: NdmpVersion,
    /// Connection timeout in seconds.
    #[serde(default = "default_timeout")]
    pub connect_timeout_secs: u64,
    /// Data operation timeout in seconds.
    #[serde(default = "default_data_timeout")]
    pub data_timeout_secs: u64,
}

fn default_port() -> u16 { NDMP_PORT }
fn default_auth() -> NdmpAuthType { NdmpAuthType::Md5 }
fn default_version() -> NdmpVersion { NdmpVersion::V4 }
fn default_timeout() -> u64 { 30 }
fn default_data_timeout() -> u64 { 86400 }

impl Default for NdmpConfig {
    fn default() -> Self {
        Self {
            host: "filer.local".into(),
            port: NDMP_PORT,
            username: "root".into(),
            password: String::new(),
            auth_type: NdmpAuthType::Md5,
            version: NdmpVersion::V4,
            connect_timeout_secs: 30,
            data_timeout_secs: 86400,
        }
    }
}

// ─── Server info / discovery ────────────────────────────────────

/// Information about the NDMP server (from CONFIG_GET_SERVER_INFO).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NdmpServerInfo {
    pub vendor_name: String,
    pub product_name: String,
    pub revision_number: String,
    pub supported_versions: Vec<u32>,
    pub supported_auth_types: Vec<NdmpAuthType>,
}

/// Filesystem info (from CONFIG_GET_FS_INFO).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NdmpFilesystem {
    pub fs_logical_device: String,
    pub fs_physical_device: String,
    pub fs_type: String,
    pub total_size_bytes: u64,
    pub used_size_bytes: u64,
    pub available_size_bytes: u64,
    pub fs_status: String,
    /// Environment variables supported for this filesystem.
    #[serde(default)]
    pub env_vars: BTreeMap<String, String>,
}

/// Tape device info (from CONFIG_GET_TAPE_INFO).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NdmpTapeDevice {
    pub device_name: String,
    pub device_type: String,
    pub model: String,
    pub capabilities: Vec<String>,
}

// ─── Backup / restore types ─────────────────────────────────────

/// NDMP backup request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NdmpBackupRequest {
    pub job_id: String,
    /// Filesystem to back up (from NdmpFilesystem.fs_logical_device).
    pub filesystem: String,
    /// Backup type (dump, tar, smtape).
    pub backup_type: NdmpBackupType,
    /// NDMP environment variables for the backup.
    #[serde(default)]
    pub env_vars: BTreeMap<String, String>,
    /// Backup level (0=full, 1-9=incremental).
    #[serde(default)]
    pub level: u32,
    /// Where to send data (tape device or TCP address).
    pub data_destination: DataDestination,
    /// Operator for audit.
    pub operator: String,
}

/// NDMP backup format.
///
/// Built-in variants cover the four well-known NDMP wire formats
/// plus the spec's `VendorSpecific` placeholder. Operators with
/// emerging vendor formats (CephFS dumps, IBM Spectrum Protect
/// extensions, etc.) use `Custom(String)` for deployment-named
/// formats — the runtime NDMP driver supplies the format handler.
/// `#[non_exhaustive]` so future spec additions are additive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NdmpBackupType {
    /// UNIX dump format (NetApp default, most common).
    Dump,
    /// POSIX tar.
    Tar,
    /// NetApp SnapMirror-to-tape (block-level, fastest).
    Smtape,
    /// ZFS send stream.
    ZfsSend,
    /// Vendor-specific format (legacy spec placeholder).
    VendorSpecific,
    /// Deployment-defined wire format (e.g. `cephfs_dump`,
    /// `ibm_sp_extn_v2`, `pure_async_dump`).
    Custom(String),
}

impl NdmpBackupType {
    pub fn id(&self) -> String {
        match self {
            Self::Dump => "dump".into(),
            Self::Tar => "tar".into(),
            Self::Smtape => "smtape".into(),
            Self::ZfsSend => "zfs_send".into(),
            Self::VendorSpecific => "vendor_specific".into(),
            Self::Custom(s) => s.clone(),
        }
    }
}

/// Where NDMP sends backup data.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DataDestination {
    /// Local tape device on the filer.
    LocalTape { device: String },
    /// TCP connection to backup server (3-way backup).
    TcpTarget { host: String, port: u16 },
    /// Local disk path on the filer.
    LocalDisk { path: String },
}

/// NDMP backup progress/status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NdmpBackupStatus {
    pub job_id: String,
    pub state: DataState,
    pub bytes_processed: u64,
    pub estimated_bytes_remaining: u64,
    pub elapsed_secs: u64,
    pub throughput_mbps: f64,
    pub error: Option<String>,
}

/// NDMP backup result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NdmpBackupResult {
    pub job_id: String,
    pub filesystem: String,
    pub backup_type: NdmpBackupType,
    pub level: u32,
    pub status: NdmpBackupOutcome,
    pub bytes_written: u64,
    pub started_at: DateTime<Utc>,
    pub completed_at: DateTime<Utc>,
    pub duration_secs: u64,
    pub throughput_mbps: f64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NdmpBackupOutcome {
    Success,
    PartialSuccess,
    Failed,
    Aborted,
}

// ─── NDMP XDR message framing ───────────────────────────────────

/// NDMP message header (XDR-encoded, 24 bytes).
#[derive(Debug, Clone)]
pub struct NdmpHeader {
    pub sequence: u32,
    pub time_stamp: u32,
    pub message_type: u32, // 0=request, 1=reply
    pub message_code: u32,
    pub reply_sequence: u32,
    pub error_code: u32,
}

impl NdmpHeader {
    pub fn request(sequence: u32, message: NdmpMessage) -> Self {
        Self {
            sequence,
            time_stamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as u32,
            message_type: 0,
            message_code: message as u32,
            reply_sequence: 0,
            error_code: 0,
        }
    }

    /// Encode header to 24 bytes (XDR big-endian).
    pub fn to_bytes(&self) -> [u8; 24] {
        let mut buf = [0u8; 24];
        buf[0..4].copy_from_slice(&self.sequence.to_be_bytes());
        buf[4..8].copy_from_slice(&self.time_stamp.to_be_bytes());
        buf[8..12].copy_from_slice(&self.message_type.to_be_bytes());
        buf[12..16].copy_from_slice(&self.message_code.to_be_bytes());
        buf[16..20].copy_from_slice(&self.reply_sequence.to_be_bytes());
        buf[20..24].copy_from_slice(&self.error_code.to_be_bytes());
        buf
    }

    /// Decode header from 24 bytes.
    pub fn from_bytes(buf: &[u8; 24]) -> Self {
        Self {
            sequence: u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]),
            time_stamp: u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]),
            message_type: u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]),
            message_code: u32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]),
            reply_sequence: u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]),
            error_code: u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]),
        }
    }

    pub fn is_reply(&self) -> bool { self.message_type == 1 }
    pub fn is_error(&self) -> bool { self.error_code != 0 }
}

/// Build the NDMP record frame: [fragment_header: 4 bytes][header: 24 bytes][body: N bytes]
/// Fragment header: MSB=1 (last fragment), lower 31 bits = length.
pub fn build_ndmp_frame(header: &NdmpHeader, body: &[u8]) -> Vec<u8> {
    let payload_len = 24 + body.len();
    let fragment_header = (payload_len as u32) | 0x80000000; // last fragment bit
    let mut frame = Vec::with_capacity(4 + payload_len);
    frame.extend_from_slice(&fragment_header.to_be_bytes());
    frame.extend_from_slice(&header.to_bytes());
    frame.extend_from_slice(body);
    frame
}

/// Build NDMP_CONNECT_OPEN body (version negotiation).
pub fn build_connect_open(version: NdmpVersion) -> Vec<u8> {
    (version as u32).to_be_bytes().to_vec()
}

/// Build NDMP_CONNECT_CLIENT_AUTH body (text auth).
pub fn build_text_auth(username: &str, password: &str) -> Vec<u8> {
    let mut body = Vec::new();
    // auth_type = TEXT (0)
    body.extend_from_slice(&0u32.to_be_bytes());
    body.extend(encode_xdr_string(username));
    body.extend(encode_xdr_string(password));
    body
}

/// Build NDMP_CONNECT_CLIENT_AUTH body with MD5 challenge-response.
///
/// NDMP MD5 auth works as follows:
/// 1. Server sends a challenge (64 bytes) in CONFIG_GET_AUTH_ATTR response
/// 2. Client computes: MD5(challenge || password padding to 64 bytes)
/// 3. Client sends: auth_type=MD5(2), username, digest(16 bytes)
pub fn build_md5_auth(username: &str, password: &str, challenge: &[u8; 64]) -> Vec<u8> {
    let mut body = Vec::new();
    // auth_type = MD5 (2)
    body.extend_from_slice(&2u32.to_be_bytes());
    // Username as XDR string
    body.extend(encode_xdr_string(username));
    // Compute MD5 digest: MD5(challenge || padded_password)
    let digest = ndmp_md5_digest(password, challenge);
    // Digest as fixed 16 bytes (not XDR string — raw bytes)
    body.extend_from_slice(&digest);
    body
}

/// Compute the NDMP MD5 challenge-response digest.
///
/// The algorithm: create a 128-byte buffer, place the challenge
/// in the first 64 bytes, pad the password into the second 64
/// bytes (repeating if needed), then MD5 the whole buffer.
pub fn ndmp_md5_digest(password: &str, challenge: &[u8; 64]) -> [u8; 16] {
    let mut buf = [0u8; 128];
    buf[..64].copy_from_slice(challenge);
    let pwd = password.as_bytes();
    for i in 0..64 {
        buf[64 + i] = if pwd.is_empty() { 0 } else { pwd[i % pwd.len()] };
    }
    // Simple MD5 implementation (for correctness, not speed)
    md5_hash(&buf)
}

/// Minimal MD5 implementation (RFC 1321).
/// Production should use a proper crate; this is self-contained.
fn md5_hash(data: &[u8]) -> [u8; 16] {
    let s: [u32; 64] = [
        7,12,17,22,7,12,17,22,7,12,17,22,7,12,17,22,
        5,9,14,20,5,9,14,20,5,9,14,20,5,9,14,20,
        4,11,16,23,4,11,16,23,4,11,16,23,4,11,16,23,
        6,10,15,21,6,10,15,21,6,10,15,21,6,10,15,21,
    ];
    let k: [u32; 64] = {
        let mut t = [0u32; 64];
        let mut i = 0;
        while i < 64 {
            t[i] = ((((i + 1) as f64).sin().abs()) * 4294967296.0) as u32;
            i += 1;
        }
        t
    };

    // Padding
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 { msg.push(0); }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0): (u32, u32, u32, u32) =
        (0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476);

    for chunk in msg.chunks(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes([chunk[i*4], chunk[i*4+1], chunk[i*4+2], chunk[i*4+3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5*i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3*i + 5) % 16),
                _ => (c ^ (b | !d), (7*i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            b = b.wrapping_add(
                (a.wrapping_add(f).wrapping_add(k[i]).wrapping_add(m[g]))
                .rotate_left(s[i])
            );
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut result = [0u8; 16];
    result[0..4].copy_from_slice(&a0.to_le_bytes());
    result[4..8].copy_from_slice(&b0.to_le_bytes());
    result[8..12].copy_from_slice(&c0.to_le_bytes());
    result[12..16].copy_from_slice(&d0.to_le_bytes());
    result
}

fn encode_xdr_string(s: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&(s.len() as u32).to_be_bytes());
    v.extend_from_slice(s.as_bytes());
    let pad = (4 - (s.len() % 4)) % 4;
    v.extend(std::iter::repeat_n(0u8, pad));
    v
}

/// Build NDMP_DATA_START_BACKUP body.
pub fn build_data_start_backup(
    backup_type: &str,
    env_vars: &BTreeMap<String, String>,
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend(encode_xdr_string(backup_type));
    body.extend_from_slice(&(env_vars.len() as u32).to_be_bytes());
    for (k, v) in env_vars {
        body.extend(encode_xdr_string(k));
        body.extend(encode_xdr_string(v));
    }
    body
}

// ─── NDMP session ───────────────────────────────────────────────

/// An NDMP session (connection to a filer).
pub struct NdmpSession {
    config: NdmpConfig,
    stream: Option<TcpStream>,
    sequence: u32,
    server_info: Option<NdmpServerInfo>,
}

impl NdmpSession {
    pub fn new(config: NdmpConfig) -> Self {
        Self {
            config,
            stream: None,
            sequence: 0,
            server_info: None,
        }
    }

    fn next_seq(&mut self) -> u32 {
        self.sequence += 1;
        self.sequence
    }

    /// Connect to the NDMP server.
    pub fn connect(&mut self) -> NdmpResult<()> {
        let addr = format!("{}:{}", self.config.host, self.config.port);
        let timeout = std::time::Duration::from_secs(self.config.connect_timeout_secs);
        let stream = TcpStream::connect_timeout(
            &addr.parse().map_err(|e| NdmpError::ConnectionFailed(format!("{addr}: {e}")))?,
            timeout,
        ).map_err(|e| NdmpError::ConnectionFailed(format!("{addr}: {e}")))?;
        stream.set_nodelay(true)?;
        self.stream = Some(stream);
        tracing::info!("NDMP connected to {addr}");
        Ok(())
    }

    /// Send a raw NDMP frame and return the response.
    pub fn send_receive(&mut self, message: NdmpMessage, body: &[u8]) -> NdmpResult<(NdmpHeader, Vec<u8>)> {
        let seq = self.next_seq();
        let stream = self.stream.as_mut()
            .ok_or_else(|| NdmpError::Protocol("not connected".into()))?;
        let header = NdmpHeader::request(seq, message);
        let frame = build_ndmp_frame(&header, body);

        stream.write_all(&frame)?;
        stream.flush()?;

        // Read response: fragment header (4 bytes)
        let mut frag_buf = [0u8; 4];
        stream.read_exact(&mut frag_buf)?;
        let frag_header = u32::from_be_bytes(frag_buf);
        let payload_len = (frag_header & 0x7FFFFFFF) as usize;

        if payload_len < 24 {
            return Err(NdmpError::Protocol(format!("response too short: {payload_len}")));
        }

        let mut payload = vec![0u8; payload_len];
        stream.read_exact(&mut payload)?;

        let mut hdr_buf = [0u8; 24];
        hdr_buf.copy_from_slice(&payload[..24]);
        let resp_header = NdmpHeader::from_bytes(&hdr_buf);
        let resp_body = payload[24..].to_vec();

        if resp_header.is_error() {
            return Err(NdmpError::Protocol(format!(
                "NDMP error code {} for message {:?}",
                resp_header.error_code, message
            )));
        }

        Ok((resp_header, resp_body))
    }

    /// Disconnect from the NDMP server.
    pub fn disconnect(&mut self) -> NdmpResult<()> {
        if let Some(mut stream) = self.stream.take() {
            let seq = self.next_seq();
            let header = NdmpHeader::request(seq, NdmpMessage::ConnectClose);
            let frame = build_ndmp_frame(&header, &[]);
            let _ = stream.write_all(&frame);
        }
        Ok(())
    }

    pub fn config(&self) -> &NdmpConfig { &self.config }
    pub fn server_info(&self) -> Option<&NdmpServerInfo> { self.server_info.as_ref() }
    pub fn is_connected(&self) -> bool { self.stream.is_some() }
}

impl Drop for NdmpSession {
    fn drop(&mut self) {
        let _ = self.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults() {
        let cfg = NdmpConfig::default();
        assert_eq!(cfg.port, 10000);
        assert_eq!(cfg.auth_type, NdmpAuthType::Md5);
        assert_eq!(cfg.version, NdmpVersion::V4);
    }

    #[test]
    fn header_roundtrip() {
        let hdr = NdmpHeader::request(42, NdmpMessage::ConfigGetServerInfo);
        let bytes = hdr.to_bytes();
        let decoded = NdmpHeader::from_bytes(&bytes);
        assert_eq!(decoded.sequence, 42);
        assert_eq!(decoded.message_code, NdmpMessage::ConfigGetServerInfo as u32);
        assert!(!decoded.is_reply());
        assert!(!decoded.is_error());
    }

    #[test]
    fn frame_structure() {
        let hdr = NdmpHeader::request(1, NdmpMessage::ConnectOpen);
        let body = build_connect_open(NdmpVersion::V4);
        let frame = build_ndmp_frame(&hdr, &body);
        // Fragment header (4) + NDMP header (24) + body (4) = 32
        assert_eq!(frame.len(), 32);
        // Last fragment bit set
        let frag = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]);
        assert!(frag & 0x80000000 != 0);
        assert_eq!((frag & 0x7FFFFFFF), 28); // 24 + 4
    }

    #[test]
    fn connect_open_body() {
        let body = build_connect_open(NdmpVersion::V4);
        assert_eq!(body.len(), 4);
        let version = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
        assert_eq!(version, 4);
    }

    #[test]
    fn text_auth_body() {
        let body = build_text_auth("admin", "pass");
        assert!(body.len() > 12); // auth_type(4) + user_len(4) + "admin"(8 padded) + pass_len(4) + "pass"(4)
        let auth_type = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
        assert_eq!(auth_type, 0); // TEXT
    }

    #[test]
    fn data_start_backup_body() {
        let mut env = BTreeMap::new();
        env.insert("LEVEL".into(), "0".into());
        env.insert("FILESYSTEM".into(), "/vol/data".into());
        let body = build_data_start_backup("dump", &env);
        assert!(body.len() > 20);
    }

    #[test]
    fn backup_request_serializes() {
        let req = NdmpBackupRequest {
            job_id: "ndmp-001".into(),
            filesystem: "/vol/data".into(),
            backup_type: NdmpBackupType::Dump,
            env_vars: {
                let mut m = BTreeMap::new();
                m.insert("LEVEL".into(), "0".into());
                m.insert("HIST".into(), "y".into());
                m
            },
            level: 0,
            data_destination: DataDestination::LocalTape { device: "/dev/nst0".into() },
            operator: "admin".into(),
        };
        let json = serde_json::to_string_pretty(&req).unwrap();
        assert!(json.contains("ndmp-001"));
        assert!(json.contains("/vol/data"));
        let back: NdmpBackupRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.backup_type, NdmpBackupType::Dump);
    }

    #[test]
    fn backup_result_serializes() {
        let result = NdmpBackupResult {
            job_id: "ndmp-001".into(),
            filesystem: "/vol/data".into(),
            backup_type: NdmpBackupType::Smtape,
            level: 0,
            status: NdmpBackupOutcome::Success,
            bytes_written: 500_000_000_000,
            started_at: Utc::now(),
            completed_at: Utc::now(),
            duration_secs: 3600,
            throughput_mbps: 138.9,
            error: None,
        };
        let json = serde_json::to_string(&result).unwrap();
        let back: NdmpBackupResult = serde_json::from_str(&json).unwrap();
        assert_eq!(back.status, NdmpBackupOutcome::Success);
        assert_eq!(back.bytes_written, 500_000_000_000);
    }

    #[test]
    fn filesystem_info_serializes() {
        let fs = NdmpFilesystem {
            fs_logical_device: "/vol/data".into(),
            fs_physical_device: "/dev/md0".into(),
            fs_type: "wafl".into(),
            total_size_bytes: 10 * 1024 * 1024 * 1024 * 1024,
            used_size_bytes: 7 * 1024 * 1024 * 1024 * 1024,
            available_size_bytes: 3 * 1024 * 1024 * 1024 * 1024,
            fs_status: "online".into(),
            env_vars: {
                let mut m = BTreeMap::new();
                m.insert("TYPE".into(), "dump,tar,smtape".into());
                m
            },
        };
        let json = serde_json::to_string_pretty(&fs).unwrap();
        assert!(json.contains("wafl"));
    }

    #[test]
    fn server_info_serializes() {
        let info = NdmpServerInfo {
            vendor_name: "NetApp".into(),
            product_name: "ONTAP".into(),
            revision_number: "9.14.1".into(),
            supported_versions: vec![3, 4],
            supported_auth_types: vec![NdmpAuthType::Md5, NdmpAuthType::Text],
        };
        let json = serde_json::to_string(&info).unwrap();
        let back: NdmpServerInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(back.vendor_name, "NetApp");
        assert!(back.supported_versions.contains(&4));
    }

    #[test]
    fn three_way_backup_config() {
        let req = NdmpBackupRequest {
            job_id: "3way-001".into(),
            filesystem: "/vol/data".into(),
            backup_type: NdmpBackupType::Dump,
            env_vars: BTreeMap::new(),
            level: 1,
            data_destination: DataDestination::TcpTarget {
                host: "backup-server.local".into(),
                port: 10001,
            },
            operator: "admin".into(),
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("backup-server.local"));
        assert!(json.contains("tcp_target"));
    }

    #[test]
    fn session_lifecycle() {
        let cfg = NdmpConfig::default();
        let session = NdmpSession::new(cfg);
        assert!(!session.is_connected());
        assert!(session.server_info().is_none());
    }

    #[test]
    fn ndmp_message_values() {
        assert_eq!(NdmpMessage::ConnectOpen as u32, 0x900);
        assert_eq!(NdmpMessage::DataStartBackup as u32, 0x401);
        assert_eq!(NdmpMessage::MoverListen as u32, 0x501);
    }
}
