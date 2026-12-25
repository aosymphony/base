//! THE RECORDED RUN AGAINST A REAL STORE (maturity rule "live = real
//! product"): one conformance pass over a store named by URL, written as a
//! JSON record. Ignored by default; `scripts/live-run.sh` runs it.
//!
//! ```text
//! AO_LIVE_STORAGE_URL   s3://ao-live?endpoint=http://<rgw>:7480&profile=rgw
//!                       (azblob://…, gs://…, file:///…: the factory's URLs)
//! AO_LIVE_RECORD        where the JSON record goes (default: stdout only)
//! AO_LIVE_STREAM_MIB    the streamed object's size (default 24: multipart on every profile)
//! ```
//!
//! Credentials come by reference as the factory reads them
//! (`env:AWS_ACCESS_KEY_ID` …); the record names the URL without its query.

use std::io::Read;
use std::time::Instant;

use base_stor_read::{ObservedStorage, Storage, StorageFactory, StorageMetrics};
use sha2::{Digest, Sha256};

struct Step {
    name: &'static str,
    ok: bool,
    ms: u128,
    note: String,
}

fn step(steps: &mut Vec<Step>, name: &'static str, f: impl FnOnce() -> Result<String, String>) {
    let t = Instant::now();
    let r = f();
    let ms = t.elapsed().as_millis();
    eprintln!("{name}: {} ({ms} ms) {}", if r.is_ok() { "ok" } else { "FAILED" }, r.as_ref().map_or_else(|e| e.clone(), |n| n.clone()));
    steps.push(Step { name, ok: r.is_ok(), ms, note: r.unwrap_or_else(|e| e) });
}

#[test]
#[ignore = "a recorded run against a real store: scripts/live-run.sh"]
fn live_storage_conformance() {
    let Ok(url) = std::env::var("AO_LIVE_STORAGE_URL") else {
        eprintln!("AO_LIVE_STORAGE_URL unset — skipped");
        return;
    };
    let mib: usize = std::env::var("AO_LIVE_STREAM_MIB").ok().and_then(|v| v.parse().ok()).unwrap_or(24);
    let metrics = StorageMetrics::new();
    let inner = StorageFactory::new().open_url(&url).expect("the store opens");
    let s = ObservedStorage::new(inner, "live", metrics.clone());
    let run = format!("ao-live-{}-{}", chrono::Utc::now().format("%Y%m%dT%H%M%SZ"), std::process::id());
    let k = |n: &str| format!("{run}/{n}");
    let mut steps = Vec::new();
    let small = b"ao live conformance\n".repeat(64);

    step(&mut steps, "put", || s.put_object(&k("small"), &small).map(|st| format!("{} bytes", st.bytes_written)).map_err(|e| e.to_string()));
    step(&mut steps, "get", || match s.get_object(&k("small")) {
        Ok(Some(b)) if b == small => Ok("bytes equal".into()),
        Ok(other) => Err(format!("got {:?} bytes", other.map(|b| b.len()))),
        Err(e) => Err(e.to_string()),
    });
    step(&mut steps, "range", || match s.get_object_range(&k("small"), 20, 20) {
        Ok(Some(b)) if b[..] == small[20..40] => Ok("20 bytes at 20".into()),
        other => Err(format!("{other:?}")),
    });
    step(&mut steps, "head", || match (s.head_object(&k("small")), s.head_object(&k("absent"))) {
        (Ok(true), Ok(false)) => Ok("present / absent".into()),
        other => Err(format!("{other:?}")),
    });
    let big = mib << 20;
    let mut want = Sha256::new();
    step(&mut steps, "put_stream", || {
        let mut src = std::io::repeat(0x5a).take(big as u64);
        want.update(vec![0x5a; big]);
        s.put_object_stream(&k("big"), &mut src, None).map(|st| format!("{} bytes streamed", st.bytes_written)).map_err(|e| e.to_string())
    });
    let want = hex_of(&want.finalize());
    step(&mut steps, "get_stream", || {
        let mut r = s.get_object_reader(&k("big")).map_err(|e| e.to_string())?.ok_or("missing")?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        let mut n = 0usize;
        loop {
            let m = r.read(&mut buf).map_err(|e| e.to_string())?;
            if m == 0 {
                break;
            }
            h.update(&buf[..m]);
            n += m;
        }
        let got = hex_of(&h.finalize());
        if got == want && n == big {
            Ok(format!("{n} bytes, sha256 equal"))
        } else {
            Err(format!("{n} bytes, sha256 {got} != {want}"))
        }
    });
    step(&mut steps, "list", || match s.list_prefix(&format!("{run}/")) {
        Ok(mut v) => {
            v.sort();
            if v == [k("big"), k("small")] {
                Ok("2 keys".into())
            } else {
                Err(format!("{v:?}"))
            }
        }
        Err(e) => Err(e.to_string()),
    });
    step(&mut steps, "object_lock", || s.has_object_lock().map(|b| format!("bucket locks objects: {b}")).map_err(|e| e.to_string()));
    step(&mut steps, "delete", || {
        s.delete_object(&k("small")).and_then(|_| s.delete_object(&k("big"))).map_err(|e| e.to_string())?;
        match s.head_object(&k("small")) {
            Ok(false) => Ok("gone".into()),
            other => Err(format!("{other:?}")),
        }
    });

    let ok = steps.iter().all(|s| s.ok);
    let shown = url.split('?').next().unwrap_or(&url).to_string();
    let record = serde_json::json!({
        "kind": "base-storage-live-run",
        "store": shown,
        "profile": url.split('?').nth(1).unwrap_or("").split('&').find_map(|p| p.strip_prefix("profile=")).unwrap_or(""),
        "run": run,
        "at": chrono::Utc::now().to_rfc3339(),
        "stream_mib": mib,
        "ok": ok,
        "steps": steps.iter().map(|s| serde_json::json!({"step": s.name, "ok": s.ok, "ms": s.ms, "note": s.note})).collect::<Vec<_>>(),
        "metrics": metrics.render_prometheus(),
    });
    let text = serde_json::to_string_pretty(&record).unwrap();
    println!("{text}");
    if let Ok(p) = std::env::var("AO_LIVE_RECORD") {
        std::fs::write(&p, &text).expect("the record is written");
    }
    assert!(ok, "a step failed — see the record");
}

fn hex_of(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The pass itself, proven on a local directory (so the recorded run is
/// known to work before it meets a real store).
#[test]
fn the_conformance_pass_runs_on_a_local_store() {
    let dir = std::env::temp_dir().join(format!("ao-live-selftest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rec = dir.join("record.json");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["live_storage_conformance", "--ignored", "--exact", "--nocapture"])
        .env("AO_LIVE_STORAGE_URL", format!("file://{}", dir.join("store").display()))
        .env("AO_LIVE_STREAM_MIB", "3")
        .env("AO_LIVE_RECORD", &rec)
        .status()
        .unwrap();
    assert!(status.success());
    let r: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&rec).unwrap()).unwrap();
    assert_eq!(r["ok"], true);
    assert_eq!(r["steps"].as_array().unwrap().len(), 9);
    let _ = std::fs::remove_dir_all(dir);
}
