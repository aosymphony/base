//! THE FILE-BACKED TAPE EMULATION — what every test runs on; no device.
//!
//! A cartridge is a DIRECTORY; each tape file is one file in it,
//! `00000000.tf`, `00000001.tf`, … — the boundaries between the files are
//! the filemarks. A file being written is `<n>.open` until its filemark
//! renames it; a writer that dies without one leaves the `.open` file, which
//! the next open of the cartridge closes the way the `st` driver does when a
//! device is closed after a write (it writes the filemark) — the file is
//! there, torn where the writer stopped.
//!
//! The medium's rules are kept: writing positioned before the end of data
//! ERASES that file and every one after it; an optional CAPACITY makes the
//! cartridge full (`ErrorKind::StorageFull`, the data that fitted is
//! written — the file is torn), which is how spanning a pool's cartridges
//! is tested.
//!
//! HARDWARE ENCRYPTION is emulated ([`super::keys`]): with a key set, a new
//! tape file gets its KAD and the key's fingerprint beside it
//! (`<n>.kad`, the clear KAD a real drive writes with each record) and its
//! payload scrambled; reading it needs the same key in the drive.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use super::drive::{TapeDrive, TapePos};
use super::keys::TapeKey;

/// One emulated cartridge in one emulated drive.
pub struct FileTapeDrive {
    dir: PathBuf,
    block_size: usize,
    capacity: Option<u64>,
    /// The tape file the drive stands in (or at the start of).
    file: u64,
    /// Bytes into the current file.
    offset: u64,
    writer: Option<fs::File>,
    reader: Option<io::BufReader<fs::File>>,
    /// The key set in the drive (hardware encryption).
    key: Option<TapeKey>,
    /// The file being written is encrypted (with `key`).
    writing_encrypted: bool,
    /// The file being read is encrypted (with `key`).
    reading_encrypted: bool,
}

fn name(n: u64) -> String {
    format!("{n:08}.tf")
}

fn open_name(n: u64) -> String {
    format!("{n:08}.open")
}

fn kad_name(n: u64) -> String {
    format!("{n:08}.kad")
}

impl FileTapeDrive {
    /// Load the cartridge at `dir` (created when new — a blank cartridge).
    /// A file left `.open` by a writer that died is closed (terminated by
    /// its filemark, as `st` does on close). The drive stands at file 0.
    pub fn open(dir: &Path, block_size: usize, capacity: Option<u64>) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        for e in fs::read_dir(dir)?.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if let Some(stem) = n.strip_suffix(".open") {
                // a live writer holds its file locked: only a dead one's is closed
                let f = fs::OpenOptions::new().read(true).open(e.path())?;
                if f.try_lock().is_ok() {
                    drop(f);
                    fs::rename(e.path(), dir.join(format!("{stem}.tf")))?;
                }
            }
        }
        Ok(Self { dir: dir.to_path_buf(), block_size: block_size.max(512), capacity, file: 0, offset: 0, writer: None, reader: None, key: None, writing_encrypted: false, reading_encrypted: false })
    }

    /// The cartridge's directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The number of tape files on the cartridge.
    pub fn count(&self) -> io::Result<u64> {
        let mut n = 0;
        while self.dir.join(name(n)).is_file() || self.dir.join(open_name(n)).is_file() {
            n += 1;
        }
        Ok(n)
    }

    fn used(&self) -> io::Result<u64> {
        let mut total = 0;
        for e in fs::read_dir(&self.dir)?.flatten() {
            if e.file_name().to_string_lossy().ends_with(".kad") {
                continue; // the KAD is no payload
            }
            total += e.metadata()?.len();
        }
        Ok(total)
    }

    /// The KAD and key fingerprint tape file `n` was written with.
    fn file_kad(&self, n: u64) -> io::Result<Option<(String, String)>> {
        match fs::read_to_string(self.dir.join(kad_name(n))) {
            Ok(t) => {
                let mut l = t.lines();
                Ok(Some((l.next().unwrap_or("").to_string(), l.next().unwrap_or("").to_string())))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// TEST ONLY: the writer dies — the current file stays `.open`, no
    /// filemark (the next [`FileTapeDrive::open`] closes it).
    pub fn crash(mut self) {
        self.writer.take();
        self.reader.take();
        std::mem::forget(self);
    }

    fn close_writer(&mut self) -> io::Result<()> {
        if let Some(mut w) = self.writer.take() {
            w.flush()?;
            drop(w);
            // a write not ended by a filemark gets one (st on close/space)
            fs::rename(self.dir.join(open_name(self.file)), self.dir.join(name(self.file)))?;
            self.file += 1;
            self.offset = 0;
        }
        Ok(())
    }

    /// Erase tape file `from` and every one after it.
    fn erase_from(&self, from: u64) -> io::Result<()> {
        let mut n = from;
        loop {
            let a = self.dir.join(name(n));
            let b = self.dir.join(open_name(n));
            let (ea, eb) = (a.is_file(), b.is_file());
            if !ea && !eb {
                return Ok(());
            }
            if ea {
                fs::remove_file(a)?;
            }
            if eb {
                fs::remove_file(b)?;
            }
            let k = self.dir.join(kad_name(n));
            if k.is_file() {
                fs::remove_file(k)?;
            }
            n += 1;
        }
    }
}

impl Drop for FileTapeDrive {
    fn drop(&mut self) {
        let _ = self.close_writer();
    }
}

impl TapeDrive for FileTapeDrive {
    fn block_size(&self) -> usize {
        self.block_size
    }

    fn position(&mut self, file: u64) -> io::Result<()> {
        self.close_writer()?;
        self.reader = None;
        let count = self.count()?;
        if file > count {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("tape file {file}: the cartridge holds {count} (end of data)")));
        }
        self.file = file;
        self.offset = 0;
        Ok(())
    }

    fn position_eod(&mut self) -> io::Result<u64> {
        self.close_writer()?;
        self.reader = None;
        let count = self.count()?;
        self.file = count;
        self.offset = 0;
        Ok(count)
    }

    fn tell(&mut self) -> io::Result<TapePos> {
        Ok(TapePos { file: self.file, block: self.offset / self.block_size as u64 })
    }

    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.reader = None;
        if self.writer.is_none() {
            // writing here erases this file and everything after it
            self.erase_from(self.file)?;
            let w = fs::OpenOptions::new().create_new(true).write(true).open(self.dir.join(open_name(self.file)))?;
            // held while the file is written: another opener of the cartridge
            // leaves a live writer's file alone
            w.lock()?;
            self.writer = Some(w);
            self.offset = 0;
            self.writing_encrypted = false;
            if let Some(k) = &self.key {
                fs::write(self.dir.join(kad_name(self.file)), format!("{}\n{}\n", k.kad(), k.fingerprint()))?;
                self.writing_encrypted = true;
            }
        }
        let fits = match self.capacity {
            Some(cap) => cap.saturating_sub(self.used()?).min(data.len() as u64) as usize,
            None => data.len(),
        };
        let w = self.writer.as_mut().expect("writer");
        match (&self.key, self.writing_encrypted) {
            (Some(k), true) => {
                let mut scrambled = data[..fits].to_vec();
                k.emulate_xor(self.file, self.offset, &mut scrambled);
                w.write_all(&scrambled)?;
            }
            _ => w.write_all(&data[..fits])?,
        }
        self.offset += fits as u64;
        if fits < data.len() {
            w.flush()?;
            return Err(io::Error::new(io::ErrorKind::StorageFull, format!("end of medium: cartridge {} is full", self.dir.display())));
        }
        Ok(())
    }

    fn write_filemark(&mut self) -> io::Result<()> {
        self.reader = None;
        if self.writer.is_none() {
            // an empty tape file: two filemarks in a row
            self.erase_from(self.file)?;
            let w = fs::File::create(self.dir.join(open_name(self.file)))?;
            w.lock()?;
            self.writer = Some(w);
        }
        self.close_writer()
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.close_writer()?;
        if self.reader.is_none() {
            let p = self.dir.join(name(self.file));
            let f = fs::File::open(&p).map_err(|e| {
                if e.kind() == io::ErrorKind::NotFound {
                    io::Error::new(io::ErrorKind::UnexpectedEof, format!("tape file {}: end of data", self.file))
                } else {
                    e
                }
            })?;
            self.reading_encrypted = match self.file_kad(self.file)? {
                None => false,
                Some((kad, fp)) => match &self.key {
                    Some(k) if k.kad() == kad && k.fingerprint() == fp => true,
                    Some(k) => {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            format!("tape file {} is encrypted with key {kad}; the drive holds key {} (another key)", self.file, k.kad()),
                        ))
                    }
                    None => return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("tape file {} is encrypted with key {kad}; the drive holds no key", self.file))),
                },
            };
            let mut r = io::BufReader::with_capacity(self.block_size, f);
            if self.offset > 0 {
                io::copy(&mut (&mut r).take(self.offset), &mut io::sink())?;
            }
            self.reader = Some(r);
        }
        let n = self.reader.as_mut().expect("reader").read(buf)?;
        if self.reading_encrypted {
            if let Some(k) = &self.key {
                k.emulate_xor(self.file, self.offset, &mut buf[..n]);
            }
        }
        if n == 0 && !buf.is_empty() {
            // the filemark: stand at the next file
            self.reader = None;
            self.file += 1;
            self.offset = 0;
            return Ok(0);
        }
        self.offset += n as u64;
        Ok(n)
    }

    fn set_encryption(&mut self, key: Option<&TapeKey>) -> io::Result<()> {
        if self.writer.is_some() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "the key changes between tape files only (a file is being written)"));
        }
        self.reader = None; // the next read checks the file against the new key
        self.key = key.cloned();
        Ok(())
    }

    fn record_kad(&mut self) -> io::Result<Option<String>> {
        Ok(self.file_kad(self.file)?.map(|(kad, _)| kad))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::drive::read_file;

    #[test]
    fn files_between_filemarks_are_read_back_by_number() {
        let d = tempfile::tempdir().unwrap();
        let mut t = FileTapeDrive::open(d.path(), 512, None).unwrap();
        for (i, s) in ["zero", "one", "two"].iter().enumerate() {
            assert_eq!(t.position_eod().unwrap(), i as u64);
            t.write(s.as_bytes()).unwrap();
            t.write_filemark().unwrap();
        }
        t.position(1).unwrap();
        assert_eq!(read_file(&mut t, None).unwrap(), b"one");
        // the read stops at the filemark and stands at the next file
        assert_eq!(t.tell().unwrap().file, 2);
        assert_eq!(read_file(&mut t, None).unwrap(), b"two");
        assert_eq!(t.position_eod().unwrap(), 3);
        assert!(t.position(4).is_err(), "nothing after the end of data");
    }

    #[test]
    fn a_write_before_the_end_of_data_erases_the_rest_as_on_the_medium() {
        let d = tempfile::tempdir().unwrap();
        let mut t = FileTapeDrive::open(d.path(), 512, None).unwrap();
        for s in ["a", "b", "c"] {
            t.write(s.as_bytes()).unwrap();
            t.write_filemark().unwrap();
        }
        t.position(1).unwrap();
        t.write(b"B").unwrap();
        t.write_filemark().unwrap();
        assert_eq!(t.position_eod().unwrap(), 2, "file 2 is gone");
        t.position(1).unwrap();
        assert_eq!(read_file(&mut t, None).unwrap(), b"B");
    }

    #[test]
    fn a_full_cartridge_says_so_and_keeps_what_fitted() {
        let d = tempfile::tempdir().unwrap();
        let mut t = FileTapeDrive::open(d.path(), 512, Some(10)).unwrap();
        t.write(b"12345").unwrap();
        t.write_filemark().unwrap();
        let e = t.write(b"abcdefgh").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::StorageFull);
        t.write_filemark().unwrap();
        t.position(1).unwrap();
        assert_eq!(read_file(&mut t, None).unwrap(), b"abcde", "torn where the medium ended");
    }

    #[test]
    fn a_writer_that_dies_leaves_its_file_torn_and_terminated_on_the_next_load() {
        let d = tempfile::tempdir().unwrap();
        let mut t = FileTapeDrive::open(d.path(), 512, None).unwrap();
        t.write(b"done").unwrap();
        t.write_filemark().unwrap();
        t.write(b"half").unwrap();
        t.crash();
        let mut t = FileTapeDrive::open(d.path(), 512, None).unwrap();
        assert_eq!(t.position_eod().unwrap(), 2);
        t.position(1).unwrap();
        assert_eq!(read_file(&mut t, None).unwrap(), b"half");
    }

    #[test]
    fn a_second_opener_leaves_a_live_writers_file_alone() {
        let d = tempfile::tempdir().unwrap();
        let mut w = FileTapeDrive::open(d.path(), 512, None).unwrap();
        w.write(b"in progress").unwrap();
        let _r = FileTapeDrive::open(d.path(), 512, None).unwrap();
        assert!(d.path().join("00000000.open").is_file(), "still being written");
        w.write_filemark().unwrap();
        assert!(d.path().join("00000000.tf").is_file());
    }

    #[test]
    fn a_read_resumes_inside_a_file_and_tell_counts_blocks() {
        let d = tempfile::tempdir().unwrap();
        let mut t = FileTapeDrive::open(d.path(), 512, None).unwrap();
        t.write(&vec![7u8; 2048]).unwrap();
        assert_eq!(t.tell().unwrap(), TapePos { file: 0, block: 4 });
        t.write_filemark().unwrap();
        t.position(0).unwrap();
        let mut b = [0u8; 1024];
        let mut got = 0;
        while got < b.len() {
            got += t.read(&mut b[got..]).unwrap();
        }
        assert_eq!(t.tell().unwrap(), TapePos { file: 0, block: 2 });
        assert_eq!(read_file(&mut t, None).unwrap().len(), 1024, "the rest of the file");
    }

    #[test]
    fn an_encrypted_tape_file_needs_its_key_and_carries_its_kad() {
        let d = tempfile::tempdir().unwrap();
        let k1 = TapeKey::new("k1", [1u8; 32]).unwrap();
        let k2 = TapeKey::new("k2", [2u8; 32]).unwrap();
        let mut t = FileTapeDrive::open(d.path(), 512, None).unwrap();
        t.write(b"clear").unwrap();
        t.write_filemark().unwrap();
        t.set_encryption(Some(&k1)).unwrap();
        t.write(b"secret-payload").unwrap();
        assert!(t.set_encryption(None).is_err(), "never inside a tape file");
        t.write_filemark().unwrap();
        assert_ne!(std::fs::read(d.path().join("00000001.tf")).unwrap(), b"secret-payload");
        t.position(1).unwrap();
        assert_eq!(t.record_kad().unwrap().as_deref(), Some("k1"));
        assert_eq!(read_file(&mut t, None).unwrap(), b"secret-payload");
        // the clear file reads with a key in the drive too (mixed)
        t.position(0).unwrap();
        assert_eq!(t.record_kad().unwrap(), None);
        assert_eq!(read_file(&mut t, None).unwrap(), b"clear");
        // another key, or none: refused, nothing handed out
        for k in [Some(&k2), None] {
            t.set_encryption(k).unwrap();
            t.position(1).unwrap();
            let e = read_file(&mut t, None).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
            assert!(e.to_string().contains("k1"), "{e}");
        }
        // a read resumed inside the file unscrambles from where it stands
        t.set_encryption(Some(&k1)).unwrap();
        t.position(1).unwrap();
        let mut b = [0u8; 7];
        let mut got = 0;
        while got < b.len() {
            got += t.read(&mut b[got..]).unwrap();
        }
        assert_eq!(&b, b"secret-");
        t.position(1).unwrap();
        // rewriting from file 1 in clear drops its KAD
        t.set_encryption(None).unwrap();
        t.write(b"again").unwrap();
        t.write_filemark().unwrap();
        assert!(!d.path().join("00000001.kad").exists());
        t.position(1).unwrap();
        assert_eq!(read_file(&mut t, None).unwrap(), b"again");
    }
}
