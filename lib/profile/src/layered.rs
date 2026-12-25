//! # layered — one value per field from files, environment and flags
//!
//! A profile field is decided per field, lowest layer first:
//!
//! 1. the built-in default (none for every field today)
//! 2. the profile files, in the order given — a later file sets only the
//!    fields it names (`$AO_HOME/config/profiles.yaml`, then
//!    `$AO_HOME/config/profiles.d/*.yaml` sorted by name, see
//!    [`default_layer_paths`])
//! 3. the environment: `AO_API_URL`, `AO_KV_PATH`, `AO_UI_BASE_URL`,
//!    `AO_NAMESPACE` (the names the family CLIs already read); an empty
//!    variable is unset
//! 4. the flags the caller passes ([`FlagLayer`])
//!
//! Every resolved field carries its [`Provenance`], so a CLI can say where
//! a value came from (`--show-origin`). Secret references are merged the
//! same way (a later file's `api_token_ref` replaces an earlier one); the
//! values are resolved after the merge, never stored.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{
    load_from, resolve_secret_with, select_active_with_env, EnvReader, KeyringStore, Profile, ProfileError, ProfileResult,
    ProfilesConfig, ResolvedProfile, SecretRef,
};

/// The fields a layer can set, as the profile file names them.
pub const FIELDS: &[&str] = &["api_url", "kv_path", "ui_base_url", "default_namespace", "partner_id_ref", "api_token_ref", "partner_token_ref"];

/// The environment variable of each plain field.
pub const ENV_VARS: &[(&str, &str)] = &[("api_url", "AO_API_URL"), ("kv_path", "AO_KV_PATH"), ("ui_base_url", "AO_UI_BASE_URL"), ("default_namespace", "AO_NAMESPACE")];

/// Where a field's value came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "layer", rename_all = "lowercase")]
pub enum Provenance {
    /// Nobody set it.
    Unset,
    /// A profile file (path, profile name).
    File { path: PathBuf, profile: String },
    /// An environment variable.
    Env { var: String },
    /// A flag of the caller (`--api-url`).
    Flag { flag: String },
}

impl std::fmt::Display for Provenance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Provenance::Unset => write!(f, "unset"),
            Provenance::File { path, profile } => write!(f, "file {} (profile {profile})", path.display()),
            Provenance::Env { var } => write!(f, "env {var}"),
            Provenance::Flag { flag } => write!(f, "flag {flag}"),
        }
    }
}

/// The flags of the caller: `Some` overrides every other layer.
#[derive(Debug, Clone, Default)]
pub struct FlagLayer {
    pub api_url: Option<String>,
    pub kv_path: Option<PathBuf>,
    pub ui_base_url: Option<String>,
    pub default_namespace: Option<String>,
}

/// One profile file read as a layer.
#[derive(Debug, Clone)]
pub struct FileLayer {
    pub path: PathBuf,
    pub config: ProfilesConfig,
}

/// The default layer files: `profiles.yaml` beside [`crate::default_config_path`],
/// then `profiles.d/*.yaml` in the same directory, sorted by file name.
/// Only files that exist are listed.
pub fn default_layer_paths() -> Vec<PathBuf> {
    layer_paths_in(&crate::default_config_path())
}

/// [`default_layer_paths`] for a given main file.
pub fn layer_paths_in(main: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if main.is_file() {
        out.push(main.to_path_buf());
    }
    if let Some(dir) = main.parent().map(|d| d.join("profiles.d")) {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let mut extra: Vec<PathBuf> = rd
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_file() && matches!(p.extension().and_then(|e| e.to_str()), Some("yaml" | "yml")))
                .collect();
            extra.sort();
            out.extend(extra);
        }
    }
    out
}

/// Read the layer files (each must parse; a missing file is an error).
pub fn load_layers(paths: &[PathBuf]) -> ProfileResult<Vec<FileLayer>> {
    paths.iter().map(|p| Ok(FileLayer { path: p.clone(), config: load_from(p)? })).collect()
}

/// The files merged into one config: profiles field by field, `current`
/// from the last file that names it.
pub fn merge_files(layers: &[FileLayer]) -> ProfilesConfig {
    let mut out = ProfilesConfig::default();
    for l in layers {
        if l.config.current.is_some() {
            out.current = l.config.current.clone();
        }
        for (name, p) in &l.config.profiles {
            let into = out.profiles.entry(name.clone()).or_default();
            merge_profile(into, p);
        }
    }
    out
}

fn merge_profile(into: &mut Profile, p: &Profile) {
    macro_rules! take {
        ($($f:ident),*) => { $( if p.$f.is_some() { into.$f = p.$f.clone(); } )* };
    }
    take!(api_url, kv_path, ui_base_url, default_namespace, partner_id_ref, api_token_ref, partner_token_ref);
}

/// The active profile, every field decided by layer, with its provenance.
#[derive(Debug, Clone)]
pub struct LayeredProfile {
    pub resolved: ResolvedProfile,
    /// field name ([`FIELDS`]) → where the value (or the secret reference) came from.
    pub provenance: BTreeMap<&'static str, Provenance>,
}

impl LayeredProfile {
    /// Where `field` came from (`Unset` for an unknown field).
    pub fn origin(&self, field: &str) -> Provenance {
        self.provenance.get(field).cloned().unwrap_or(Provenance::Unset)
    }
}

/// Resolve the active profile over the layers. The active profile is chosen
/// as [`select_active_with_env`] chooses it on the merged files; with no
/// profile at all (no files, nothing named) the environment and the flags
/// still apply to an unnamed profile `""`, so a CLI works without a file.
pub fn resolve_layered(
    files: &[FileLayer],
    explicit: Option<&str>,
    env: &dyn EnvReader,
    flags: &FlagLayer,
    keyring: &dyn KeyringStore,
) -> ProfileResult<LayeredProfile> {
    let merged = merge_files(files);
    let (name, base) = match select_active_with_env(&merged, explicit, env) {
        Ok((n, p)) => (n.to_string(), p.clone()),
        Err(ProfileError::NoActiveProfile) if merged.profiles.is_empty() => (String::new(), Profile::default()),
        Err(e) => return Err(e),
    };
    let mut prov: BTreeMap<&'static str, Provenance> = FIELDS.iter().map(|f| (*f, Provenance::Unset)).collect();
    // file provenance: the last file that names the field in this profile
    for l in files {
        if let Some(p) = l.config.profiles.get(&name) {
            for f in FIELDS {
                if field_set(p, f) {
                    prov.insert(*f, Provenance::File { path: l.path.clone(), profile: name.clone() });
                }
            }
        }
    }
    let mut api_url = base.api_url.clone();
    let mut kv_path = base.kv_path.clone();
    let mut ui_base_url = base.ui_base_url.clone();
    let mut default_namespace = base.default_namespace.clone();
    for (field, var) in ENV_VARS {
        if let Some(v) = env.get(var).filter(|v| !v.is_empty()) {
            match *field {
                "api_url" => api_url = Some(v),
                "kv_path" => kv_path = Some(PathBuf::from(v)),
                "ui_base_url" => ui_base_url = Some(v),
                _ => default_namespace = Some(v),
            }
            prov.insert(*field, Provenance::Env { var: (*var).to_string() });
        }
    }
    let mut flag = |field: &'static str, flag: &str, set: bool| {
        if set {
            prov.insert(field, Provenance::Flag { flag: flag.to_string() });
        }
    };
    flag("api_url", "--api-url", flags.api_url.is_some());
    flag("kv_path", "--kv-path", flags.kv_path.is_some());
    flag("ui_base_url", "--ui-base-url", flags.ui_base_url.is_some());
    flag("default_namespace", "--namespace", flags.default_namespace.is_some());
    let resolve_opt = |r: &Option<SecretRef>| r.as_ref().and_then(|r| resolve_secret_with(r, env, keyring).ok());
    Ok(LayeredProfile {
        resolved: ResolvedProfile {
            name,
            api_url: flags.api_url.clone().or(api_url),
            kv_path: flags.kv_path.clone().or(kv_path),
            ui_base_url: flags.ui_base_url.clone().or(ui_base_url),
            default_namespace: flags.default_namespace.clone().or(default_namespace),
            partner_id: resolve_opt(&base.partner_id_ref),
            api_token: resolve_opt(&base.api_token_ref),
            partner_token: resolve_opt(&base.partner_token_ref),
        },
        provenance: prov,
    })
}

/// [`resolve_layered`] over the default layer files, the real environment
/// and the OS credential store.
pub fn resolve_layered_default(explicit: Option<&str>, flags: &FlagLayer) -> ProfileResult<LayeredProfile> {
    let files = load_layers(&default_layer_paths())?;
    resolve_layered(&files, explicit, &crate::RealEnv, flags, &crate::OsKeyring)
}

fn field_set(p: &Profile, f: &str) -> bool {
    match f {
        "api_url" => p.api_url.is_some(),
        "kv_path" => p.kv_path.is_some(),
        "ui_base_url" => p.ui_base_url.is_some(),
        "default_namespace" => p.default_namespace.is_some(),
        "partner_id_ref" => p.partner_id_ref.is_some(),
        "api_token_ref" => p.api_token_ref.is_some(),
        "partner_token_ref" => p.partner_token_ref.is_some(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{StubEnv, StubKeyring};

    fn layer(path: &str, yaml: &str) -> FileLayer {
        FileLayer { path: PathBuf::from(path), config: serde_yaml::from_str(yaml).unwrap() }
    }

    fn two_files() -> Vec<FileLayer> {
        vec![
            layer(
                "/appl/ao/config/profiles.yaml",
                "current: prod\nprofiles:\n  prod:\n    api_url: https://a\n    kv_path: /var/kv\n    default_namespace: prod\n    api_token_ref: {kind: env, name: T1}\n",
            ),
            layer("/appl/ao/config/profiles.d/10-site.yaml", "profiles:\n  prod:\n    api_url: https://b\n    api_token_ref: {kind: env, name: T2}\n"),
        ]
    }

    #[test]
    fn a_later_file_sets_only_the_fields_it_names() {
        let lp = resolve_layered(&two_files(), None, &StubEnv::new().with("T2", "t2"), &FlagLayer::default(), &StubKeyring::default()).unwrap();
        assert_eq!(lp.resolved.name, "prod");
        assert_eq!(lp.resolved.api_url.as_deref(), Some("https://b"));
        assert_eq!(lp.resolved.kv_path, Some(PathBuf::from("/var/kv")));
        assert_eq!(lp.resolved.api_token.as_deref(), Some("t2"));
        assert_eq!(lp.origin("api_url"), Provenance::File { path: "/appl/ao/config/profiles.d/10-site.yaml".into(), profile: "prod".into() });
        assert_eq!(lp.origin("kv_path"), Provenance::File { path: "/appl/ao/config/profiles.yaml".into(), profile: "prod".into() });
        assert_eq!(lp.origin("ui_base_url"), Provenance::Unset);
    }

    #[test]
    fn env_beats_files_and_flags_beat_env() {
        let env = StubEnv::new().with("AO_API_URL", "https://env").with("AO_NAMESPACE", "ns-env").with("AO_KV_PATH", "");
        let flags = FlagLayer { api_url: Some("https://flag".into()), ..Default::default() };
        let lp = resolve_layered(&two_files(), None, &env, &flags, &StubKeyring::default()).unwrap();
        assert_eq!(lp.resolved.api_url.as_deref(), Some("https://flag"));
        assert_eq!(lp.origin("api_url"), Provenance::Flag { flag: "--api-url".into() });
        assert_eq!(lp.resolved.default_namespace.as_deref(), Some("ns-env"));
        assert_eq!(lp.origin("default_namespace"), Provenance::Env { var: "AO_NAMESPACE".into() });
        // an empty variable is unset: the file's value stands
        assert_eq!(lp.resolved.kv_path, Some(PathBuf::from("/var/kv")));
    }

    #[test]
    fn no_file_at_all_still_takes_env_and_flags() {
        let env = StubEnv::new().with("AO_UI_BASE_URL", "https://ui");
        let flags = FlagLayer { kv_path: Some("/tmp/kv".into()), ..Default::default() };
        let lp = resolve_layered(&[], None, &env, &flags, &StubKeyring::default()).unwrap();
        assert_eq!(lp.resolved.name, "");
        assert_eq!(lp.resolved.ui_base_url.as_deref(), Some("https://ui"));
        assert_eq!(lp.resolved.kv_path, Some(PathBuf::from("/tmp/kv")));
    }

    #[test]
    fn a_named_profile_that_no_file_has_is_still_an_error() {
        let err = resolve_layered(&two_files(), Some("ghost"), &StubEnv::new(), &FlagLayer::default(), &StubKeyring::default()).unwrap_err();
        assert!(matches!(err, ProfileError::ProfileNotFound(n) if n == "ghost"));
    }

    #[test]
    fn current_comes_from_the_last_file_that_names_it() {
        let files = vec![
            layer("/a.yaml", "current: a\nprofiles:\n  a: {api_url: x}\n  b: {api_url: y}\n"),
            layer("/b.yaml", "current: b\n"),
        ];
        let m = merge_files(&files);
        assert_eq!(m.current.as_deref(), Some("b"));
        assert_eq!(m.profiles.len(), 2);
    }

    #[test]
    fn layer_paths_are_the_main_file_then_profiles_d_sorted() {
        let d = tempfile::tempdir().unwrap();
        let main = d.path().join("profiles.yaml");
        std::fs::write(&main, "profiles: {}\n").unwrap();
        std::fs::create_dir(d.path().join("profiles.d")).unwrap();
        for n in ["20-b.yaml", "10-a.yml", "notes.txt"] {
            std::fs::write(d.path().join("profiles.d").join(n), "profiles: {}\n").unwrap();
        }
        let paths = layer_paths_in(&main);
        let names: Vec<String> = paths.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["profiles.yaml", "10-a.yml", "20-b.yaml"]);
        assert_eq!(load_layers(&paths).unwrap().len(), 3);
    }

    #[test]
    fn provenance_is_shown_and_serialised() {
        assert_eq!(Provenance::Env { var: "AO_API_URL".into() }.to_string(), "env AO_API_URL");
        let j = serde_yaml::to_string(&Provenance::Flag { flag: "--kv-path".into() }).unwrap();
        assert!(j.contains("layer: flag"), "{j}");
    }
}
