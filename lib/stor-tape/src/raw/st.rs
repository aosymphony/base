//! THE LINUX `st(4)` DRIVE — a real tape through the non-rewinding device
//! `/dev/nstN`. COMPILED, NOT RUN: no test opens a device; the unit tests
//! cover what needs none (the `mt` command lines, the status parse, the
//! refusal of a device that is not there).
//!
//! Without `unsafe` (the crate forbids it) there is no `MTIOCTOP` ioctl, so
//! the drive is driven the way an operator drives it:
//!
//! - DATA through the device file: the drive is put in VARIABLE-block mode
//!   (`mt setblk 0`), and every `write(2)` of at most `block_size` bytes is
//!   one tape record; a `read(2)` with a buffer of `block_size` returns one
//!   record, and 0 at a filemark (the drive then stands after it).
//! - A FILEMARK by closing the device after a write: `st` writes one when a
//!   device written to is closed (an empty tape file: `mt weof 1`).
//! - POSITIONING with `mt(1)` on the closed device: `asf N` (to the start of
//!   tape file N), `eod`, `status` (the file and block number). `st` allows
//!   one open of a drive at a time, which is why the device is closed first.
//!
//! WHAT RUNS AS ROOT: nothing here needs root when the operator gives the
//! service account the drive (`/dev/nst*` group `tape`, the changer's
//! `/dev/sg*` to the same group) — see the design page.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::drive::{TapeDrive, TapePos};

/// Runs `mt` (a seam, so the command lines are tested without a drive).
pub trait MtRunner: Send {
    /// Run `mt <args>`; its stdout.
    fn run(&self, mt: &str, args: &[String]) -> io::Result<String>;
}

/// The real `mt`.
pub struct ProcessMt;

impl MtRunner for ProcessMt {
    fn run(&self, mt: &str, args: &[String]) -> io::Result<String> {
        let out = Command::new(mt).args(args).output().map_err(|e| io::Error::new(e.kind(), format!("{mt}: {e}")))?;
        if !out.status.success() {
            return Err(io::Error::other(format!("{mt} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim())));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

enum Open {
    None,
    Read(std::fs::File),
    Write(std::fs::File),
}

/// One `st` drive.
pub struct StDrive {
    dev: PathBuf,
    block_size: usize,
    mt: String,
    runner: Box<dyn MtRunner>,
    open: Open,
    rbuf: Vec<u8>,
    rpos: usize,
    rlen: usize,
}

/// `File number=3, block number=17, partition=0.` (mt-st), or the
/// `file number = 3` / `block number = 17` lines of other `mt`s.
pub fn parse_status(text: &str) -> Option<TapePos> {
    let find = |what: &str| -> Option<u64> {
        let lower = text.to_ascii_lowercase();
        let i = lower.find(what)? + what.len();
        let rest = lower[i..].trim_start().strip_prefix('=')?.trim_start();
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
        digits.parse::<i64>().ok().map(|n| n.max(0) as u64)
    };
    Some(TapePos { file: find("file number")?, block: find("block number").unwrap_or(0) })
}

impl StDrive {
    /// The drive at `dev` (a non-rewinding `/dev/nstN`), put in variable-block
    /// mode. Refused when the device is not there.
    pub fn open(dev: &Path, block_size: usize, mt: &str) -> io::Result<Self> {
        Self::with_runner(dev, block_size, mt, Box::new(ProcessMt))
    }

    pub fn with_runner(dev: &Path, block_size: usize, mt: &str, runner: Box<dyn MtRunner>) -> io::Result<Self> {
        if !dev.exists() {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("tape drive {}: no such device", dev.display())));
        }
        let name = dev.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with("st") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("tape drive {}: a rewinding device — a chain needs the non-rewinding one (/dev/n{name})", dev.display()),
            ));
        }
        let d = StDrive { dev: dev.to_path_buf(), block_size: block_size.max(512), mt: mt.to_string(), runner, open: Open::None, rbuf: Vec::new(), rpos: 0, rlen: 0 };
        d.mt(&["setblk", "0"])?;
        Ok(d)
    }

    /// The `mt` arguments for an operation on this drive.
    pub fn mt_args(&self, op: &[&str]) -> Vec<String> {
        let mut a = vec!["-f".to_string(), self.dev.display().to_string()];
        a.extend(op.iter().map(|s| s.to_string()));
        a
    }

    fn mt(&self, op: &[&str]) -> io::Result<String> {
        self.runner.run(&self.mt, &self.mt_args(op))
    }

    /// Close the device; after a write that writes the filemark.
    fn close(&mut self) -> io::Result<()> {
        match std::mem::replace(&mut self.open, Open::None) {
            Open::Write(mut f) => {
                f.flush()?;
                f.sync_all().ok();
            }
            Open::Read(_) | Open::None => {}
        }
        self.rpos = 0;
        self.rlen = 0;
        Ok(())
    }

    fn map_write_err(e: io::Error) -> io::Error {
        // ENOSPC at the end of the medium (after the early warning)
        if e.raw_os_error() == Some(28) {
            io::Error::new(io::ErrorKind::StorageFull, format!("end of medium: {e}"))
        } else {
            e
        }
    }
}

impl Drop for StDrive {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl TapeDrive for StDrive {
    fn block_size(&self) -> usize {
        self.block_size
    }

    fn position(&mut self, file: u64) -> io::Result<()> {
        self.close()?;
        self.mt(&["asf", &file.to_string()]).map(|_| ())
    }

    fn position_eod(&mut self) -> io::Result<u64> {
        self.close()?;
        self.mt(&["eod"])?;
        Ok(self.tell()?.file)
    }

    fn tell(&mut self) -> io::Result<TapePos> {
        // a file being written is ended first (the device closes)
        self.close()?;
        let s = self.mt(&["status"])?;
        parse_status(&s).ok_or_else(|| io::Error::other(format!("{} status: no file number in {s:?}", self.mt)))
    }

    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        if !matches!(self.open, Open::Write(_)) {
            self.close()?;
            let f = std::fs::OpenOptions::new().write(true).open(&self.dev)?;
            self.open = Open::Write(f);
        }
        let Open::Write(f) = &mut self.open else { unreachable!() };
        for rec in data.chunks(self.block_size) {
            f.write_all(rec).map_err(Self::map_write_err)?;
        }
        Ok(())
    }

    fn write_filemark(&mut self) -> io::Result<()> {
        if matches!(self.open, Open::Write(_)) {
            return self.close();
        }
        self.close()?;
        self.mt(&["weof", "1"]).map(|_| ())
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !matches!(self.open, Open::Read(_)) {
            self.close()?;
            self.open = Open::Read(std::fs::File::open(&self.dev)?);
            self.rbuf.resize(self.block_size, 0);
        }
        if self.rpos == self.rlen {
            let Open::Read(f) = &mut self.open else { unreachable!() };
            // one record per read(2); 0 = the filemark (the drive stands after it)
            self.rlen = f.read(&mut self.rbuf)?;
            self.rpos = 0;
            if self.rlen == 0 {
                return Ok(0);
            }
        }
        let n = (self.rlen - self.rpos).min(buf.len());
        buf[..n].copy_from_slice(&self.rbuf[self.rpos..self.rpos + n]);
        self.rpos += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Fake(Arc<Mutex<Vec<Vec<String>>>>, String);

    impl MtRunner for Fake {
        fn run(&self, mt: &str, args: &[String]) -> io::Result<String> {
            let mut v = vec![mt.to_string()];
            v.extend(args.iter().cloned());
            self.0.lock().unwrap().push(v);
            Ok(self.1.clone())
        }
    }

    /// A stand-in "device": a plain file in a temp dir — never /dev.
    fn fake_dev(d: &tempfile::TempDir) -> PathBuf {
        let p = d.path().join("nst0");
        std::fs::write(&p, b"").unwrap();
        p
    }

    #[test]
    fn positioning_is_mt_on_the_closed_device() {
        let d = tempfile::tempdir().unwrap();
        let dev = fake_dev(&d);
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut t = StDrive::with_runner(&dev, 262144, "mt", Box::new(Fake(log.clone(), "File number=4, block number=0, partition=0.\n".into()))).unwrap();
        t.position(3).unwrap();
        assert_eq!(t.position_eod().unwrap(), 4);
        t.write_filemark().unwrap();
        let dev_s = dev.display().to_string();
        let got = log.lock().unwrap().clone();
        let want: Vec<Vec<String>> = [
            vec!["setblk", "0"],
            vec!["asf", "3"],
            vec!["eod"],
            vec!["status"],
            vec!["weof", "1"],
        ]
        .iter()
        .map(|op| {
            let mut v = vec!["mt".to_string(), "-f".into(), dev_s.clone()];
            v.extend(op.iter().map(|s| s.to_string()));
            v
        })
        .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn the_status_of_either_mt_is_read() {
        assert_eq!(parse_status("File number=3, block number=17, partition=0.\n"), Some(TapePos { file: 3, block: 17 }));
        assert_eq!(parse_status("drive type = 114\nfile number = 2\nblock number = 0\n"), Some(TapePos { file: 2, block: 0 }));
        assert_eq!(parse_status("File number=0, block number=-1, partition=0."), Some(TapePos { file: 0, block: 0 }));
        assert_eq!(parse_status("no tape"), None);
    }

    #[test]
    fn a_missing_or_rewinding_device_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let e = StDrive::with_runner(&d.path().join("nst9"), 512, "mt", Box::new(Fake(log.clone(), String::new()))).err().unwrap();
        assert!(e.to_string().contains("no such device"), "{e}");
        let st = d.path().join("st0");
        std::fs::write(&st, b"").unwrap();
        let e = StDrive::with_runner(&st, 512, "mt", Box::new(Fake(log.clone(), String::new()))).err().unwrap();
        assert!(e.to_string().contains("non-rewinding"), "{e}");
        assert!(log.lock().unwrap().is_empty(), "nothing ran");
    }

    #[test]
    fn data_goes_through_the_device_file_one_record_per_block() {
        // the stand-in device is a plain file: what is written is what a
        // read returns (a file has no filemarks — the read ends at its end)
        let d = tempfile::tempdir().unwrap();
        let dev = fake_dev(&d);
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut t = StDrive::with_runner(&dev, 512, "mt", Box::new(Fake(log, "File number=0, block number=0.".into()))).unwrap();
        t.write(&[1u8; 1300]).unwrap();
        t.write_filemark().unwrap();
        assert_eq!(std::fs::read(&dev).unwrap().len(), 1300);
        let mut b = [0u8; 2000];
        assert_eq!(t.read(&mut b).unwrap(), 512, "one record");
    }
}
