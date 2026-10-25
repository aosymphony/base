//! THE TAPE LIBRARY DEFINITIONS — which libraries a host may write chains
//! to, and how each is reached. A `tape://<library>/<pool>` chain names a
//! library and a pool defined here; nothing about a library is hard-coded.
//!
//! The file: `$AO_TAPE_LIBRARIES`, else `$AO_HOME/config/tape/libraries.yaml`
//! (the AO configuration root, never the owner's `~/.config`):
//!
//! ```yaml
//! libraries:
//!   lib0:
//!     driver: st              # st (a Linux st(4) drive) | emulated (tests)
//!     drives: [/dev/nst0]     # st: the non-rewinding device(s)
//!     changer: /dev/sg5       # st: the medium changer (mtx), optional
//!     block_size: 262144      # bytes per tape block (default 256 KiB)
//!     pools:
//!       pool-a:
//!         volumes: [A00001L9, A00002L9]   # the pool's cartridges, in order
//!   emu:
//!     driver: emulated
//!     dir: /scratch/tapes     # one directory per cartridge (dir/<volume>)
//!     capacity: 64M           # bytes per emulated cartridge, optional
//!     pools:
//!       p1: {volumes: [E00001, E00002]}
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::drive::TapeDrive;
use super::emulated::FileTapeDrive;
use super::st::StDrive;
use crate::TapeError;

/// How a library's drives are reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TapeDriver {
    /// The file-backed emulation: a directory per cartridge.
    Emulated,
    /// A Linux `st(4)` drive (`/dev/nstN`), positioned with `mt(1)`.
    St,
}

/// One pool: the cartridges a chain is appended to, in order.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PoolDef {
    pub volumes: Vec<String>,
}

/// One library.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LibraryDef {
    pub driver: TapeDriver,
    /// emulated: the directory holding one directory per cartridge.
    #[serde(default)]
    pub dir: Option<PathBuf>,
    /// emulated: bytes per cartridge (`64M`, `1G`, a number).
    #[serde(default)]
    pub capacity: Option<String>,
    /// st: the non-rewinding devices; the first is used.
    #[serde(default)]
    pub drives: Vec<String>,
    /// st: the medium changer device (`mtx -f`); none = the cartridge is
    /// loaded by hand (or a VTL presents it).
    #[serde(default)]
    pub changer: Option<String>,
    /// st: the `mt` command (default `mt`).
    #[serde(default)]
    pub mt: Option<String>,
    #[serde(default = "default_block_size")]
    pub block_size: usize,
    #[serde(default)]
    pub pools: BTreeMap<String, PoolDef>,
}

fn default_block_size() -> usize {
    256 * 1024
}

/// The definitions file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LibraryDefs {
    #[serde(default)]
    pub libraries: BTreeMap<String, LibraryDef>,
    /// Where they were read from.
    #[serde(skip)]
    pub source: PathBuf,
}

/// `64M` / `1G` / `512K` / a number of bytes (powers of 1024).
pub fn parse_size(s: &str) -> Option<u64> {
    let t = s.trim();
    let (num, mul) = match t.char_indices().find(|(_, c)| c.is_ascii_alphabetic()) {
        Some((i, _)) => {
            let unit = t[i..].trim_end_matches(['i', 'B', 'b']).to_ascii_uppercase();
            let m: u64 = match unit.as_str() {
                "K" => 1 << 10,
                "M" => 1 << 20,
                "G" => 1 << 30,
                "T" => 1 << 40,
                "" => 1,
                _ => return None,
            };
            (&t[..i], m)
        }
        None => (t, 1),
    };
    num.trim().parse::<u64>().ok().map(|n| n * mul)
}

impl LibraryDefs {
    /// The definitions file this host reads: `$AO_TAPE_LIBRARIES`, else
    /// `$AO_HOME/config/tape/libraries.yaml` (`AO_HOME` default `/appl/ao`).
    pub fn path() -> PathBuf {
        if let Some(p) = std::env::var_os("AO_TAPE_LIBRARIES").filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
        let home = std::env::var_os("AO_HOME").filter(|p| !p.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/appl/ao"));
        home.join("config").join("tape").join("libraries.yaml")
    }

    /// Read this host's definitions ([`LibraryDefs::path`]).
    pub fn load() -> Result<Self, TapeError> {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Result<Self, TapeError> {
        let err = |msg: String| TapeError::Catalog { path: path.display().to_string(), msg };
        let text = std::fs::read_to_string(path).map_err(|e| {
            err(if e.kind() == std::io::ErrorKind::NotFound {
                "no tape library definitions — a tape:// chain names a library defined there (or in the file $AO_TAPE_LIBRARIES names)".to_string()
            } else {
                e.to_string()
            })
        })?;
        let mut defs: LibraryDefs = serde_yaml::from_str(&text).map_err(|e| err(format!("tape library definitions: {e}")))?;
        defs.source = path.to_path_buf();
        for (name, lib) in &defs.libraries {
            match lib.driver {
                TapeDriver::Emulated if lib.dir.is_none() => return Err(err(format!("library {name}: an emulated library needs `dir`"))),
                TapeDriver::St if lib.drives.is_empty() => return Err(err(format!("library {name}: an st library needs `drives`"))),
                _ => {}
            }
            if let Some(c) = &lib.capacity {
                parse_size(c).ok_or_else(|| err(format!("library {name}: capacity {c:?} is no size")))?;
            }
            for (p, pool) in &lib.pools {
                if pool.volumes.is_empty() {
                    return Err(err(format!("library {name}: pool {p} has no volumes")));
                }
            }
        }
        Ok(defs)
    }

    /// A library by name, refused by name (listing the defined ones).
    pub fn library(&self, name: &str) -> Result<&LibraryDef, TapeError> {
        self.libraries.get(name).ok_or_else(|| TapeError::Catalog {
            path: self.source.display().to_string(),
            msg: format!(
                "no tape library {name:?} is defined (defined: {})",
                if self.libraries.is_empty() { "none".to_string() } else { self.libraries.keys().cloned().collect::<Vec<_>>().join(", ") }
            ),
        })
    }
}

impl LibraryDef {
    /// A pool by name, refused by name.
    pub fn pool(&self, library: &str, name: &str) -> Result<&PoolDef, TapeError> {
        self.pools.get(name).ok_or_else(|| TapeError::Catalog {
            path: library.to_string(),
            msg: format!(
                "library {library} has no pool {name:?} (pools: {})",
                if self.pools.is_empty() { "none".to_string() } else { self.pools.keys().cloned().collect::<Vec<_>>().join(", ") }
            ),
        })
    }

    /// The drive with `volume` in it: the emulated cartridge's directory, or
    /// the st drive after the changer (where there is one) loaded it.
    pub fn open_drive(&self, volume: &str) -> Result<Box<dyn TapeDrive>, TapeError> {
        match self.driver {
            TapeDriver::Emulated => {
                let dir = self.dir.as_ref().expect("checked at load").join(volume);
                let cap = self.capacity.as_deref().and_then(parse_size);
                Ok(Box::new(FileTapeDrive::open(&dir, self.block_size, cap)?))
            }
            TapeDriver::St => {
                if let Some(dev) = &self.changer {
                    let changer = crate::changer::MtxChanger::new(dev);
                    crate::changer::ensure_loaded(&changer, volume, 0)?;
                }
                let dev = &self.drives[0];
                Ok(Box::new(StDrive::open(Path::new(dev), self.block_size, self.mt.as_deref().unwrap_or("mt"))?))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_definitions_name_libraries_pools_and_their_drivers() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("libraries.yaml");
        std::fs::write(
            &f,
            "libraries:\n  emu:\n    driver: emulated\n    dir: /tmp/x\n    capacity: 1M\n    pools:\n      p1: {volumes: [E1, E2]}\n  lib0:\n    driver: st\n    drives: [/dev/nst0]\n    changer: /dev/sg5\n    pools:\n      a: {volumes: [A1]}\n",
        )
        .unwrap();
        let defs = LibraryDefs::load_from(&f).unwrap();
        let emu = defs.library("emu").unwrap();
        assert_eq!(emu.driver, TapeDriver::Emulated);
        assert_eq!(emu.pool("emu", "p1").unwrap().volumes, ["E1", "E2"]);
        assert_eq!(defs.library("lib0").unwrap().block_size, 256 * 1024);
        let e = defs.library("nope").unwrap_err().to_string();
        assert!(e.contains("no tape library \"nope\"") && e.contains("emu, lib0"), "{e}");
        assert!(emu.pool("emu", "p9").unwrap_err().to_string().contains("pools: p1"));
    }

    #[test]
    fn a_definition_that_cannot_work_is_refused_at_load() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("l.yaml");
        std::fs::write(&f, "libraries:\n  e:\n    driver: emulated\n    pools: {p: {volumes: [V]}}\n").unwrap();
        assert!(LibraryDefs::load_from(&f).unwrap_err().to_string().contains("needs `dir`"));
        std::fs::write(&f, "libraries:\n  s:\n    driver: st\n    pools: {p: {volumes: [V]}}\n").unwrap();
        assert!(LibraryDefs::load_from(&f).unwrap_err().to_string().contains("needs `drives`"));
        std::fs::write(&f, "libraries:\n  e:\n    driver: emulated\n    dir: /x\n    pools: {p: {volumes: []}}\n").unwrap();
        assert!(LibraryDefs::load_from(&f).unwrap_err().to_string().contains("no volumes"));
        assert!(LibraryDefs::load_from(&d.path().join("absent.yaml")).unwrap_err().to_string().contains("no tape library definitions"));
    }

    #[test]
    fn sizes_read_in_powers_of_1024() {
        assert_eq!(parse_size("64M"), Some(64 << 20));
        assert_eq!(parse_size("1GiB"), Some(1 << 30));
        assert_eq!(parse_size("4096"), Some(4096));
        assert_eq!(parse_size("2X"), None);
    }
}
