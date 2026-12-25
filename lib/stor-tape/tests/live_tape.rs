//! THE RECORDED RUN ON A REAL TAPE LIBRARY (maturity rule "live = real
//! product"; gated on hardware: no drive or changer in the lab today).
//! Ignored by default; `scripts/live-run.sh tape` runs it.
//!
//! ```text
//! AO_LIVE_TAPE_CHANGER   the changer's device (/dev/sgN) — `mtx status`, read only
//! AO_LIVE_TAPE_DRIVE     the non-rewinding drive (/dev/nstN) — position read, read only
//! AO_LIVE_TAPE_SCRATCH   "yes": also append one record at the end of data of the
//!                        loaded cartridge and read it back (a SCRATCH cartridge only)
//! AO_LIVE_RECORD         where the JSON record goes (default: stdout only)
//! ```

use std::path::Path;
use std::time::Instant;

use base_stor_tape::raw::st::StDrive;
use base_stor_tape::raw::drive::TapeDrive;
use base_stor_tape::{MtxChanger, TapeChanger};

#[test]
#[ignore = "a recorded run on a real tape library: scripts/live-run.sh tape"]
fn live_tape_library() {
    let changer = std::env::var("AO_LIVE_TAPE_CHANGER").ok();
    let drive = std::env::var("AO_LIVE_TAPE_DRIVE").ok();
    if changer.is_none() && drive.is_none() {
        eprintln!("AO_LIVE_TAPE_CHANGER / AO_LIVE_TAPE_DRIVE unset — skipped");
        return;
    }
    let mut steps = Vec::new();
    let mut ok = true;
    let mut rec = |name: &str, r: Result<String, String>, t: Instant| {
        ok &= r.is_ok();
        eprintln!("{name}: {r:?}");
        steps.push(serde_json::json!({"step": name, "ok": r.is_ok(), "ms": t.elapsed().as_millis() as u64, "note": r.unwrap_or_else(|e| e)}));
    };
    if let Some(dev) = &changer {
        let t = Instant::now();
        let r = MtxChanger::new(dev).status().map(|s| format!("{} drive(s), {} slot(s)", s.drives.len(), s.slots.len())).map_err(|e| e.to_string());
        rec("changer_status", r, t);
    }
    if let Some(dev) = &drive {
        let t = Instant::now();
        match StDrive::open(Path::new(dev), 256 << 10, "mt") {
            Err(e) => rec("drive_open", Err(e.to_string()), t),
            Ok(mut d) => {
                rec("drive_open", Ok("variable-block mode".into()), t);
                let t = Instant::now();
                let r = d.tell().map(|p| format!("file {} block {}", p.file, p.block)).map_err(|e| e.to_string());
                rec("drive_position", r, t);
                if std::env::var("AO_LIVE_TAPE_SCRATCH").as_deref() == Ok("yes") {
                    let t = Instant::now();
                    let payload = format!("ao live tape record {}\n", chrono::Utc::now().to_rfc3339()).into_bytes();
                    let r = (|| -> std::io::Result<String> {
                        let file = d.position_eod()?;
                        d.write(&payload)?;
                        d.write_filemark()?;
                        d.position(file)?;
                        let mut buf = vec![0u8; 256 << 10];
                        let n = d.read(&mut buf)?;
                        if buf[..n] == payload[..] {
                            Ok(format!("one record at tape file {file}, read back equal"))
                        } else {
                            Err(std::io::Error::other(format!("read back {n} bytes, not the record")))
                        }
                    })()
                    .map_err(|e| e.to_string());
                    rec("scratch_append_read", r, t);
                }
            }
        }
    }
    let record = serde_json::json!({
        "kind": "base-tape-live-run",
        "changer": changer, "drive": drive,
        "at": chrono::Utc::now().to_rfc3339(),
        "ok": ok, "steps": steps,
    });
    let text = serde_json::to_string_pretty(&record).unwrap();
    println!("{text}");
    if let Ok(p) = std::env::var("AO_LIVE_RECORD") {
        std::fs::write(&p, &text).expect("the record is written");
    }
    assert!(ok, "a step failed — see the record");
}
