//! THE TAPE ABSTRACTION — what a chain needs from a drive, and nothing
//! more: write a file's data, end the file with a filemark, position to
//! the start of tape file N (or to the end of data), read a file
//! sequentially up to its filemark.
//!
//! Tape files are numbered from 0 on each cartridge: file N begins after the
//! N-th filemark. Positioning by an absolute logical BLOCK (SCSI LOCATE,
//! `mt seek`) is the design's optimisation for later; [`TapePos::block`] is
//! the block inside the current file.

use std::io;

/// Where a drive stands: the tape file and the block inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TapePos {
    pub file: u64,
    pub block: u64,
}

/// One drive with one cartridge in it.
pub trait TapeDrive: Send {
    /// The drive's block size (bytes per record written).
    fn block_size(&self) -> usize;

    /// Position at the start of tape file `file` (0-based). `file` may be
    /// the count of files on the cartridge — that is the end of data.
    fn position(&mut self, file: u64) -> io::Result<()>;

    /// Position at the END OF DATA; returns the number of complete tape
    /// files on the cartridge (= the number of the file a write starts).
    fn position_eod(&mut self) -> io::Result<u64>;

    /// Where the drive stands.
    fn tell(&mut self) -> io::Result<TapePos>;

    /// Write data into the current tape file. A write when positioned
    /// before the end of data ERASES the rest of the cartridge from here on
    /// (the medium's own rule). `ErrorKind::StorageFull` at the end of the
    /// medium: the cartridge is full, the file is torn.
    fn write(&mut self, data: &[u8]) -> io::Result<()>;

    /// End the current tape file: write a filemark.
    fn write_filemark(&mut self) -> io::Result<()>;

    /// Read sequentially from the current tape file. `Ok(0)` at the
    /// filemark — the drive then stands at the start of the next file.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;

    /// Rewind to the beginning of the cartridge.
    fn rewind(&mut self) -> io::Result<()> {
        self.position(0)
    }

    /// HARDWARE ENCRYPTION ([`super::keys`]): `Some(key)` — what is written
    /// from now on is encrypted with it and records carrying its KAD are
    /// read with it; `None` — written in clear, encrypted records refused.
    /// A drive without encryption refuses a key.
    fn set_encryption(&mut self, key: Option<&super::keys::TapeKey>) -> io::Result<()> {
        match key {
            None => Ok(()),
            Some(k) => Err(io::Error::new(io::ErrorKind::Unsupported, format!("this tape drive cannot encrypt (key {})", k.kad()))),
        }
    }

    /// The KAD of the record at the current position (stored in clear on
    /// the tape, readable without the key); `None` for a clear record, at
    /// the end of data, or on a drive without encryption.
    fn record_kad(&mut self) -> io::Result<Option<String>> {
        Ok(None)
    }
}

/// Read the current tape file to its filemark, at most `limit` bytes
/// (the rest is skipped to the filemark).
pub fn read_file(drive: &mut dyn TapeDrive, limit: Option<u64>) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; drive.block_size().max(4096)];
    loop {
        let n = drive.read(&mut buf)?;
        if n == 0 {
            return Ok(out);
        }
        match limit {
            Some(l) if out.len() as u64 >= l => {}
            Some(l) => {
                let take = ((l - out.len() as u64) as usize).min(n);
                out.extend_from_slice(&buf[..take]);
            }
            None => out.extend_from_slice(&buf[..n]),
        }
    }
}
