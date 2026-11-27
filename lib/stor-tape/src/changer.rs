//! **Changer control** — moving volumes between storage slots and drives.
//!
//! [`MtxChanger`] drives a real SCSI media changer by shelling the standard
//! `mtx(1)` tool (`mtx -f /dev/sgX status|load|unload`) and parsing its
//! status output; the binary is injectable so tests exercise the full parse +
//! argv path against a fake `mtx` script. [`MockChanger`] is the in-memory
//! double for engine-level tests. [`NoChanger`] is the changerless
//! deployment: a standalone drive or a VTL where the volume is already
//! present — `load`/`unload` are accepted no-ops and readiness is decided by
//! the volume mount alone.

use std::process::Command;
use std::sync::Mutex;

use crate::TapeError;

/// A drive (data-transfer element) and the volume loaded in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveState {
    pub index: u32,
    pub volume: Option<String>,
}

/// A storage slot and the volume parked in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotState {
    pub index: u32,
    pub volume: Option<String>,
}

/// The changer's view of the library.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangerStatus {
    pub drives: Vec<DriveState>,
    pub slots: Vec<SlotState>,
}

impl ChangerStatus {
    /// The drive currently holding `volume`, if any.
    pub fn drive_holding(&self, volume: &str) -> Option<u32> {
        self.drives
            .iter()
            .find(|d| d.volume.as_deref() == Some(volume))
            .map(|d| d.index)
    }

    /// The slot currently parking `volume`, if any.
    pub fn slot_holding(&self, volume: &str) -> Option<u32> {
        self.slots
            .iter()
            .find(|s| s.volume.as_deref() == Some(volume))
            .map(|s| s.index)
    }

    /// First empty storage slot (unload destination).
    pub fn first_empty_slot(&self) -> Option<u32> {
        self.slots.iter().find(|s| s.volume.is_none()).map(|s| s.index)
    }
}

/// Load/unload seam. All methods take `&self` (backends synchronize
/// internally) so a changer can be shared behind a `Box`/`Arc`.
pub trait TapeChanger: Send + Sync {
    fn status(&self) -> Result<ChangerStatus, TapeError>;
    /// Ensure `volume` is in `drive` (move it from its slot if needed).
    /// Loading a volume already in that drive is a no-op.
    fn load(&self, volume: &str, drive: u32) -> Result<(), TapeError>;
    /// Return whatever is in `drive` to a storage slot.
    fn unload(&self, drive: u32) -> Result<(), TapeError>;
}

/// Ensure `volume` is in `drive`, **swapping** if the drive holds another
/// volume (unload it to a slot first) — the single-drive library's normal
/// motion. Errors if `volume` sits in a *different* drive (multi-drive
/// coordination is the operator's call, not an implicit steal).
pub fn ensure_loaded(
    changer: &dyn TapeChanger,
    volume: &str,
    drive: u32,
) -> Result<(), TapeError> {
    let st = changer.status()?;
    match st.drive_holding(volume) {
        Some(d) if d == drive => return Ok(()),
        Some(d) => {
            return Err(TapeError::Changer(format!(
                "volume {volume} is in drive {d}, not {drive} — unload it first"
            )))
        }
        None => {}
    }
    if st.drives.iter().any(|dr| dr.index == drive && dr.volume.is_some()) {
        changer.unload(drive)?;
    }
    changer.load(volume, drive)
}

/// Changerless deployment: standalone drive / VTL. `status` is empty (the
/// mount decides readiness); `load`/`unload` are accepted no-ops.
pub struct NoChanger;

impl TapeChanger for NoChanger {
    fn status(&self) -> Result<ChangerStatus, TapeError> {
        Ok(ChangerStatus::default())
    }
    fn load(&self, _volume: &str, _drive: u32) -> Result<(), TapeError> {
        Ok(())
    }
    fn unload(&self, _drive: u32) -> Result<(), TapeError> {
        Ok(())
    }
}

/// In-memory changer for tests: real slot/drive state, real occupancy rules.
pub struct MockChanger {
    state: Mutex<ChangerStatus>,
}

impl MockChanger {
    pub fn new(drives: u32, volumes_in_slots: &[&str]) -> Self {
        let state = ChangerStatus {
            drives: (0..drives).map(|i| DriveState { index: i, volume: None }).collect(),
            slots: volumes_in_slots
                .iter()
                .enumerate()
                .map(|(i, v)| SlotState {
                    index: i as u32 + 1,
                    volume: (!v.is_empty()).then(|| v.to_string()),
                })
                .collect(),
        };
        Self { state: Mutex::new(state) }
    }
}

impl TapeChanger for MockChanger {
    fn status(&self) -> Result<ChangerStatus, TapeError> {
        Ok(self.state.lock().unwrap().clone())
    }

    fn load(&self, volume: &str, drive: u32) -> Result<(), TapeError> {
        let mut st = self.state.lock().unwrap();
        if st.drive_holding(volume) == Some(drive) {
            return Ok(());
        }
        let slot = st
            .slot_holding(volume)
            .ok_or_else(|| TapeError::Changer(format!("volume {volume} not in any slot")))?;
        let d = st
            .drives
            .iter_mut()
            .find(|d| d.index == drive)
            .ok_or_else(|| TapeError::Changer(format!("no drive {drive}")))?;
        if d.volume.is_some() {
            return Err(TapeError::Changer(format!("drive {drive} occupied")));
        }
        d.volume = Some(volume.to_string());
        st.slots.iter_mut().find(|s| s.index == slot).unwrap().volume = None;
        Ok(())
    }

    fn unload(&self, drive: u32) -> Result<(), TapeError> {
        let mut st = self.state.lock().unwrap();
        let vol = match st.drives.iter_mut().find(|d| d.index == drive) {
            Some(d) => d.volume.take(),
            None => return Err(TapeError::Changer(format!("no drive {drive}"))),
        };
        if let Some(vol) = vol {
            let slot = st
                .first_empty_slot()
                .ok_or_else(|| TapeError::Changer("no empty slot".into()))?;
            st.slots.iter_mut().find(|s| s.index == slot).unwrap().volume = Some(vol);
        }
        Ok(())
    }
}

/// The real changer: shells `mtx(1)`. The binary name is injectable so the
/// full argv + parse path is testable against a fake `mtx` script.
pub struct MtxChanger {
    device: String,
    mtx: String,
}

impl MtxChanger {
    pub fn new(device: &str) -> Self {
        Self::with_bin(device, "mtx")
    }

    pub fn with_bin(device: &str, mtx: &str) -> Self {
        Self { device: device.to_string(), mtx: mtx.to_string() }
    }

    fn run(&self, args: &[String]) -> Result<String, TapeError> {
        let out = Command::new(&self.mtx)
            .arg("-f")
            .arg(&self.device)
            .args(args)
            .output()
            .map_err(|e| TapeError::Changer(format!("exec {}: {e}", self.mtx)))?;
        if !out.status.success() {
            return Err(TapeError::Changer(format!(
                "{} -f {} {} failed: {}",
                self.mtx,
                self.device,
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

/// Parse `mtx status` output. Recognized lines (whitespace-tolerant):
///
/// ```text
/// Data Transfer Element 0:Full (Storage Element 3 Loaded):VolumeTag = VOL001
/// Data Transfer Element 1:Empty
/// Storage Element 1:Full :VolumeTag=VOL002
/// Storage Element 2:Empty
/// ```
pub fn parse_mtx_status(out: &str) -> ChangerStatus {
    let mut status = ChangerStatus::default();
    for line in out.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Data Transfer Element ") {
            let Some((idx, tail)) = rest.split_once(':') else { continue };
            let Ok(index) = idx.trim().parse::<u32>() else { continue };
            status.drives.push(DriveState { index, volume: volume_tag(tail) });
        } else if let Some(rest) = line.strip_prefix("Storage Element ") {
            // Skip import/export rows ("Storage Element 20 IMPORT/EXPORT:…").
            let Some((idx, tail)) = rest.split_once(':') else { continue };
            let idx = idx.trim();
            let Ok(index) = idx.split_whitespace().next().unwrap_or(idx).parse::<u32>() else {
                continue;
            };
            status.slots.push(SlotState { index, volume: volume_tag(tail) });
        }
    }
    status
}

fn volume_tag(tail: &str) -> Option<String> {
    let at = tail.find("VolumeTag")?;
    let rest = &tail[at + "VolumeTag".len()..];
    let rest = rest.trim_start().strip_prefix('=')?.trim();
    let tag: String = rest.split_whitespace().next().unwrap_or("").to_string();
    (!tag.is_empty()).then_some(tag)
}

impl TapeChanger for MtxChanger {
    fn status(&self) -> Result<ChangerStatus, TapeError> {
        Ok(parse_mtx_status(&self.run(&["status".to_string()])?))
    }

    fn load(&self, volume: &str, drive: u32) -> Result<(), TapeError> {
        let st = self.status()?;
        if st.drive_holding(volume) == Some(drive) {
            return Ok(());
        }
        if let Some(d) = st.drive_holding(volume) {
            return Err(TapeError::Changer(format!(
                "volume {volume} is in drive {d}, not {drive} — unload it first"
            )));
        }
        let slot = st
            .slot_holding(volume)
            .ok_or_else(|| TapeError::Changer(format!("volume {volume} not in any slot")))?;
        self.run(&["load".to_string(), slot.to_string(), drive.to_string()])?;
        Ok(())
    }

    fn unload(&self, drive: u32) -> Result<(), TapeError> {
        let st = self.status()?;
        let slot = st
            .first_empty_slot()
            .ok_or_else(|| TapeError::Changer("no empty slot to unload into".into()))?;
        self.run(&["unload".to_string(), slot.to_string(), drive.to_string()])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MAKE A FILE THIS TEST WROTE RUNNABLE, without "Text file busy": a file
    /// written by this process is, for a moment, open for writing in every child
    /// another test's thread forks just then (the descriptor is closed at that
    /// child's exec, not at its fork) — and running a file someone holds open for
    /// writing is ETXTBSY. So the file that is run is a fresh copy a child process
    /// (`install`) writes and this process only renames into place: no process of
    /// this test ever holds the executable open for writing.
    fn make_executable(path: impl AsRef<std::path::Path>) {
        let path = path.as_ref();
        let mut fresh = path.as_os_str().to_owned();
        fresh.push(".fresh");
        let st = std::process::Command::new("install").args(["-m", "755"]).arg(path).arg(&fresh).status().expect("run install");
        assert!(st.success(), "install {} failed", path.display());
        std::fs::rename(&fresh, path).unwrap();
    }

    const STATUS: &str = "\
  Storage Changer /dev/sg3:2 Drives, 4 Slots ( 1 Import/Export )
Data Transfer Element 0:Full (Storage Element 3 Loaded):VolumeTag = VOL003
Data Transfer Element 1:Empty
      Storage Element 1:Full :VolumeTag=VOL001
      Storage Element 2:Empty
      Storage Element 3:Empty
      Storage Element 4 IMPORT/EXPORT:Empty";

    #[test]
    fn parses_mtx_status() {
        let st = parse_mtx_status(STATUS);
        assert_eq!(st.drives.len(), 2);
        assert_eq!(st.drives[0].volume.as_deref(), Some("VOL003"));
        assert_eq!(st.drives[1].volume, None);
        assert_eq!(st.slot_holding("VOL001"), Some(1));
        assert_eq!(st.first_empty_slot(), Some(2));
        assert_eq!(st.drive_holding("VOL003"), Some(0));
    }

    #[test]
    fn mock_changer_moves_volumes() {
        let ch = MockChanger::new(1, &["VOL01", "VOL02", ""]);
        ch.load("VOL02", 0).unwrap();
        let st = ch.status().unwrap();
        assert_eq!(st.drive_holding("VOL02"), Some(0));
        assert_eq!(st.slot_holding("VOL02"), None);
        // Occupied drive refuses a second load.
        assert!(ch.load("VOL01", 0).is_err());
        ch.unload(0).unwrap();
        let st = ch.status().unwrap();
        assert_eq!(st.drive_holding("VOL02"), None);
        assert!(st.slot_holding("VOL02").is_some());
        // Reload after unload works; loading the loaded volume is a no-op.
        ch.load("VOL01", 0).unwrap();
        ch.load("VOL01", 0).unwrap();
    }

    #[test]
    fn mtx_changer_argv_and_parse_via_fake_binary() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.log");
        let fake = dir.path().join("mtx");
        let mut f = std::fs::File::create(&fake).unwrap();
        writeln!(
            f,
            "#!/bin/sh\necho \"$@\" >> {log}\ncase \"$3\" in\nstatus) cat <<'EOF'\n{status}\nEOF\n;;\nesac",
            log = log.display(),
            status = STATUS,
        )
        .unwrap();
        drop(f);
        make_executable(&fake);

        let ch = MtxChanger::with_bin("/dev/sg3", fake.to_str().unwrap());
        let st = ch.status().unwrap();
        assert_eq!(st.slot_holding("VOL001"), Some(1));
        // load VOL001 into drive 1 → mtx -f /dev/sg3 load 1 1
        ch.load("VOL001", 1).unwrap();
        // loading the already-loaded volume is a no-op (no extra mtx call)
        ch.load("VOL003", 0).unwrap();
        let calls = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = calls.lines().collect();
        assert!(lines.contains(&"-f /dev/sg3 status"));
        assert!(lines.contains(&"-f /dev/sg3 load 1 1"));
        assert!(!calls.contains("load 3 0"), "no-op load must not shell mtx: {calls}");
    }
}
