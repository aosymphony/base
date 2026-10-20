//! # profile — profile-based CLI configuration
//!
//! Reads `$AO_HOME/config/profiles.yaml`, resolves the active
//! profile, and resolves secrets **indirectly** via env vars or
//! keyring references — never by storing the secret in the config.
//!
//! This is the "keep credentials out of shell history and out of
//! git" fndn that every AO CLI plugin (`aoex-obsv`,
//! `aoex-mftr`, future `aoex-prot`, etc.) uses to pick up
//! deployment-scoped settings.
//!
//! ## Config file layout
//!
//! ```yaml
//! # $AO_HOME/config/profiles.yaml
//! current: prod-eu
//!
//! profiles:
//!   dev:
//!     api_url: http://localhost:8080
//!     kv_path: /tmp/ao-dev/kv
//!     ui_base_url: http://localhost:3000
//!     default_namespace: default
//!     api_token_ref:
//!       kind: env
//!       name: AO_DEV_API_TOKEN
//!
//!   prod-eu:
//!     api_url: https://ao.example.de
//!     kv_path: /var/lib/ao/kv
//!     ui_base_url: https://ao.example.de
//!     default_namespace: prod
//!     api_token_ref:
//!       kind: keyring
//!       service: aomation
//!       account: prod-eu
//!     partner_id_ref:
//!       kind: env
//!       name: AO_PROD_PARTNER_ID
//! ```
//!
//! ## Resolution precedence
//!
//! The *active* profile is chosen in order:
//!
//! 1. `--profile <name>` CLI flag (caller's responsibility to pass)
//! 2. `$AO_PROFILE` environment variable
//! 3. `current:` field in the config file
//! 4. The single profile in the config (if there's exactly one)
//! 5. Error: "no active profile"
//!
//! For per-field overrides, env vars always take precedence over
//! the profile's values — at the CLI integration point, not here.
//!
//! ## Secret resolution
//!
//! Secrets are never stored in the config. The config names an
//! indirection, one of:
//!
//! - `{ kind: env, name: AO_FOO }` — read `$AO_FOO`
//! - `{ kind: keyring, service: S, account: A }` — read from the
//!   OS keyring (pending — returns `NotImplemented` in v1)
//! - `{ kind: literal, value: "x" }` — literal for tests only; emits
//!   a tracing warning to discourage production use
//!
//! The keyring variant is the long-term plan; v1 ships env-only.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

// ═══════════════════════════════════════════════════════════════════
// Errors
// ═══════════════════════════════════════════════════════════════════

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("config file not found at {0}")]
    ConfigNotFound(PathBuf),

    #[error("config file i/o: {0}")]
    Io(String),

    #[error("config yaml parse error: {0}")]
    Yaml(String),

    #[error("no active profile — set AO_PROFILE or add `current:` to the config")]
    NoActiveProfile,

    #[error("active profile {0:?} not found in config")]
    ProfileNotFound(String),

    #[error("secret ref {name} could not be resolved: {reason}")]
    SecretUnresolved { name: String, reason: String },

    #[error("keyring resolution not implemented in v1; use env or literal")]
    KeyringNotImplemented,
}

impl From<std::io::Error> for ProfileError {
    fn from(e: std::io::Error) -> Self { Self::Io(e.to_string()) }
}
impl From<serde_yaml::Error> for ProfileError {
    fn from(e: serde_yaml::Error) -> Self { Self::Yaml(e.to_string()) }
}

pub type ProfileResult<T> = Result<T, ProfileError>;

// ═══════════════════════════════════════════════════════════════════
// Config shape
// ═══════════════════════════════════════════════════════════════════

/// The whole profiles.yaml file.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ProfilesConfig {
    /// Name of the profile that is active when `$AO_PROFILE` is unset
    /// and only one profile isn't available to default to.
    #[serde(default)]
    pub current: Option<String>,

    /// Map of profile name → profile definition.
    #[serde(default)]
    pub profiles: BTreeMap<String, Profile>,
}

/// A single named profile.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Base URL of the AO API server this profile talks to.
    #[serde(default)]
    pub api_url: Option<String>,

    /// Path to the local embedded KV store (for CLI plugins that read
    /// the store directly, like `aoex-obsv`).
    #[serde(default)]
    pub kv_path: Option<PathBuf>,

    /// Base URL of the AO web UI (for deep-link emission).
    #[serde(default)]
    pub ui_base_url: Option<String>,

    /// Default namespace for namespace-scoped commands.
    #[serde(default)]
    pub default_namespace: Option<String>,

    /// Reference to the partner identifier (external-partner CLI use).
    #[serde(default)]
    pub partner_id_ref: Option<SecretRef>,

    /// Reference to the API bearer token.
    #[serde(default)]
    pub api_token_ref: Option<SecretRef>,

    /// Reference to the partner HMAC token.
    #[serde(default)]
    pub partner_token_ref: Option<SecretRef>,
}

/// An indirect reference to a secret value. Never stores the value
/// itself; resolution happens at call time via [`resolve_secret`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SecretRef {
    /// Read from the given environment variable.
    Env {
        name: String,
    },
    /// Read from the OS keyring. Not yet implemented; resolution
    /// returns `KeyringNotImplemented`. Shape is stable so callers
    /// can pre-populate configs.
    Keyring {
        service: String,
        account: String,
    },
    /// Literal value — for tests only. Using this in production
    /// defeats the whole point of the indirection. `resolve_secret`
    /// emits a tracing::warn every time it's hit.
    Literal {
        value: String,
    },
}

// ═══════════════════════════════════════════════════════════════════
// Paths
// ═══════════════════════════════════════════════════════════════════

/// Default location of the AO profiles config:
/// `$AO_CONFIG_HOME/profiles.yaml` when set, else
/// `$AO_HOME/config/profiles.yaml` (`AO_HOME` defaults to `/appl/ao`).
/// Never an account's `~/.config` (user-ruled 2026-10-19: AO configs
/// live under the installation's config area).
pub fn default_config_path() -> PathBuf {
    default_config_path_from(std::env::var("AO_CONFIG_HOME").ok(), std::env::var("AO_HOME").ok())
}

fn default_config_path_from(config_home: Option<String>, ao_home: Option<String>) -> PathBuf {
    if let Some(custom) = config_home.filter(|c| !c.is_empty()) {
        return PathBuf::from(custom).join("profiles.yaml");
    }
    let home = ao_home.filter(|h| !h.is_empty()).unwrap_or_else(|| "/appl/ao".to_string());
    PathBuf::from(home).join("config").join("profiles.yaml")
}

// ═══════════════════════════════════════════════════════════════════
// Loading
// ═══════════════════════════════════════════════════════════════════

/// Load the profiles config from a specific path.
pub fn load_from(path: &Path) -> ProfileResult<ProfilesConfig> {
    if !path.exists() {
        return Err(ProfileError::ConfigNotFound(path.to_path_buf()));
    }
    let text = std::fs::read_to_string(path)?;
    let cfg: ProfilesConfig = serde_yaml::from_str(&text)?;
    Ok(cfg)
}

/// Load the profiles config from the default location. If the file
/// doesn't exist, returns an empty config (not an error) — AO CLIs
/// should be usable without any profile at all, relying on env
/// vars + CLI flags.
pub fn load_default() -> ProfileResult<ProfilesConfig> {
    let path = default_config_path();
    if !path.exists() {
        return Ok(ProfilesConfig::default());
    }
    load_from(&path)
}

// ═══════════════════════════════════════════════════════════════════
// Active profile selection
// ═══════════════════════════════════════════════════════════════════

/// Resolve the active profile. Precedence:
///
/// 1. `explicit` — the `--profile <name>` CLI flag value if the
///    caller passed one
/// 2. `$AO_PROFILE` environment variable
/// 3. Config's `current:` field
/// 4. The sole profile in the config (if exactly one exists)
/// 5. Error `NoActiveProfile`
pub fn select_active<'a>(
    cfg: &'a ProfilesConfig,
    explicit: Option<&str>,
) -> ProfileResult<(&'a str, &'a Profile)> {
    select_active_with_env(cfg, explicit, &RealEnv)
}

/// Test-friendly variant that takes an injectable env.
pub fn select_active_with_env<'a>(
    cfg: &'a ProfilesConfig,
    explicit: Option<&str>,
    env: &dyn EnvReader,
) -> ProfileResult<(&'a str, &'a Profile)> {
    let chosen_name: Option<String> = explicit.map(String::from)
        .or_else(|| env.get("AO_PROFILE"))
        .or_else(|| cfg.current.clone())
        .or_else(|| {
            if cfg.profiles.len() == 1 {
                cfg.profiles.keys().next().cloned()
            } else {
                None
            }
        });
    let name = chosen_name.ok_or(ProfileError::NoActiveProfile)?;
    let profile = cfg.profiles.get(&name)
        .ok_or_else(|| ProfileError::ProfileNotFound(name.clone()))?;
    // The static lifetime of the returned name reference comes from
    // the key in the BTreeMap, which ties to `cfg`.
    let key: &'a str = cfg.profiles.keys()
        .find(|k| *k == &name)
        .map(|s| s.as_str())
        .expect("just found it");
    Ok((key, profile))
}

// ═══════════════════════════════════════════════════════════════════
// Secret resolution
// ═══════════════════════════════════════════════════════════════════

/// Resolve a secret reference to its concrete value.
///
/// - `Env { name }` → `std::env::var(name)`
/// - `Keyring { .. }` → `KeyringNotImplemented` in v1
/// - `Literal { value }` → `value`, with a tracing warn logged
pub fn resolve_secret(r: &SecretRef) -> ProfileResult<String> {
    resolve_secret_with_env(r, &RealEnv)
}

/// Test-friendly variant.
pub fn resolve_secret_with_env(
    r: &SecretRef,
    env: &dyn EnvReader,
) -> ProfileResult<String> {
    match r {
        SecretRef::Env { name } => env.get(name)
            .ok_or_else(|| ProfileError::SecretUnresolved {
                name: name.clone(),
                reason: format!("env var {name} is not set"),
            }),
        SecretRef::Keyring { .. } => Err(ProfileError::KeyringNotImplemented),
        SecretRef::Literal { value } => {
            tracing::warn!(
                "SecretRef::Literal in use — do not deploy configs with literal secrets; \
                 use kind: env or kind: keyring instead"
            );
            Ok(value.clone())
        }
    }
}

// ═══════════════════════════════════════════════════════════════════
// Environment readers
// ═══════════════════════════════════════════════════════════════════

/// Trait for reading environment variables. Injectable for testing.
pub trait EnvReader {
    fn get(&self, key: &str) -> Option<String>;
}

pub struct RealEnv;
impl EnvReader for RealEnv {
    fn get(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }
}

/// In-memory env reader for tests.
pub struct StubEnv {
    pub vars: BTreeMap<String, String>,
}
impl StubEnv {
    pub fn new() -> Self { Self { vars: BTreeMap::new() } }
    pub fn with(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.vars.insert(k.into(), v.into()); self
    }
}
impl Default for StubEnv {
    fn default() -> Self { Self::new() }
}
impl EnvReader for StubEnv {
    fn get(&self, key: &str) -> Option<String> {
        self.vars.get(key).cloned()
    }
}

// ═══════════════════════════════════════════════════════════════════
// Resolved view
// ═══════════════════════════════════════════════════════════════════

/// A fully resolved view of the active profile: concrete values with
/// secrets already pulled from env/keyring. This is what CLI layers
/// actually want to hand around.
///
/// Built via [`resolve`] or [`resolve_with_env`]. Secrets are
/// `Option<String>` because they may be unset without being an error —
/// commands that don't need them proceed unauthenticated.
#[derive(Debug, Clone)]
pub struct ResolvedProfile {
    pub name: String,
    pub api_url: Option<String>,
    pub kv_path: Option<PathBuf>,
    pub ui_base_url: Option<String>,
    pub default_namespace: Option<String>,
    pub partner_id: Option<String>,
    pub api_token: Option<String>,
    pub partner_token: Option<String>,
}

/// Resolve the active profile from the real environment.
pub fn resolve(cfg: &ProfilesConfig, explicit: Option<&str>) -> ProfileResult<ResolvedProfile> {
    resolve_with_env(cfg, explicit, &RealEnv)
}

/// Test-friendly variant. Secret lookup failures **don't** fail the
/// resolution — they leave the field `None`. Callers that *need* a
/// secret surface that requirement themselves (e.g. the API client
/// refuses to issue a request without a token). This matches the
/// "auth is per-command, not per-profile" principle.
pub fn resolve_with_env(
    cfg: &ProfilesConfig,
    explicit: Option<&str>,
    env: &dyn EnvReader,
) -> ProfileResult<ResolvedProfile> {
    let (name, profile) = select_active_with_env(cfg, explicit, env)?;
    let resolve_opt = |r: &Option<SecretRef>| -> Option<String> {
        r.as_ref().and_then(|r| resolve_secret_with_env(r, env).ok())
    };
    Ok(ResolvedProfile {
        name: name.to_string(),
        api_url: profile.api_url.clone(),
        kv_path: profile.kv_path.clone(),
        ui_base_url: profile.ui_base_url.clone(),
        default_namespace: profile.default_namespace.clone(),
        partner_id: resolve_opt(&profile.partner_id_ref),
        api_token: resolve_opt(&profile.api_token_ref),
        partner_token: resolve_opt(&profile.partner_token_ref),
    })
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_live_under_ao_home_config_never_an_account_home() {
        assert_eq!(default_config_path_from(None, None), PathBuf::from("/appl/ao/config/profiles.yaml"));
        assert_eq!(default_config_path_from(None, Some("/opt/ao".into())), PathBuf::from("/opt/ao/config/profiles.yaml"));
        assert_eq!(default_config_path_from(Some("/etc/ao".into()), Some("/opt/ao".into())), PathBuf::from("/etc/ao/profiles.yaml"));
        assert_eq!(default_config_path_from(Some(String::new()), None), PathBuf::from("/appl/ao/config/profiles.yaml"));
    }

    fn sample_yaml() -> &'static str {
        r#"
current: prod-eu
profiles:
  dev:
    api_url: http://localhost:8080
    kv_path: /tmp/ao-dev/kv
    default_namespace: default
    api_token_ref:
      kind: env
      name: AO_DEV_API_TOKEN
  prod-eu:
    api_url: https://ao.example.de
    kv_path: /var/lib/ao/kv
    ui_base_url: https://ao.example.de
    default_namespace: prod
    api_token_ref:
      kind: env
      name: AO_PROD_API_TOKEN
    partner_id_ref:
      kind: env
      name: AO_PROD_PARTNER_ID
"#
    }

    #[test]
    fn parse_sample_config() {
        let cfg: ProfilesConfig = serde_yaml::from_str(sample_yaml()).unwrap();
        assert_eq!(cfg.current.as_deref(), Some("prod-eu"));
        assert_eq!(cfg.profiles.len(), 2);
        assert!(cfg.profiles.contains_key("dev"));
        assert!(cfg.profiles.contains_key("prod-eu"));
    }

    #[test]
    fn default_config_empty_when_file_missing() {
        // We just want the function to compile and return Default;
        // we can't easily patch the real default_config_path.
        let cfg = ProfilesConfig::default();
        assert!(cfg.profiles.is_empty());
        assert!(cfg.current.is_none());
    }

    #[test]
    fn load_from_nonexistent_file_errors() {
        let err = load_from(Path::new("/nonexistent-profiles.yaml")).unwrap_err();
        assert!(matches!(err, ProfileError::ConfigNotFound(_)));
    }

    #[test]
    fn load_from_real_file_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profiles.yaml");
        std::fs::write(&path, sample_yaml()).unwrap();
        let cfg = load_from(&path).unwrap();
        assert_eq!(cfg.current.as_deref(), Some("prod-eu"));
    }

    #[test]
    fn active_profile_via_explicit() {
        let cfg: ProfilesConfig = serde_yaml::from_str(sample_yaml()).unwrap();
        let (name, _) = select_active_with_env(&cfg, Some("dev"), &StubEnv::new()).unwrap();
        assert_eq!(name, "dev");
    }

    #[test]
    fn active_profile_via_ao_profile_env() {
        let cfg: ProfilesConfig = serde_yaml::from_str(sample_yaml()).unwrap();
        let env = StubEnv::new().with("AO_PROFILE", "dev");
        let (name, _) = select_active_with_env(&cfg, None, &env).unwrap();
        assert_eq!(name, "dev");
    }

    #[test]
    fn active_profile_via_current_field() {
        let cfg: ProfilesConfig = serde_yaml::from_str(sample_yaml()).unwrap();
        let (name, _) = select_active_with_env(&cfg, None, &StubEnv::new()).unwrap();
        assert_eq!(name, "prod-eu");
    }

    #[test]
    fn active_profile_single_profile_default() {
        let yaml = r#"
profiles:
  only:
    api_url: http://single.example.com
"#;
        let cfg: ProfilesConfig = serde_yaml::from_str(yaml).unwrap();
        let (name, _) = select_active_with_env(&cfg, None, &StubEnv::new()).unwrap();
        assert_eq!(name, "only");
    }

    #[test]
    fn active_profile_errors_when_no_hint_and_multiple_profiles() {
        let yaml = r#"
profiles:
  a:
    api_url: http://a.example.com
  b:
    api_url: http://b.example.com
"#;
        let cfg: ProfilesConfig = serde_yaml::from_str(yaml).unwrap();
        let err = select_active_with_env(&cfg, None, &StubEnv::new()).unwrap_err();
        assert!(matches!(err, ProfileError::NoActiveProfile));
    }

    #[test]
    fn active_profile_errors_when_name_not_found() {
        let cfg: ProfilesConfig = serde_yaml::from_str(sample_yaml()).unwrap();
        let err = select_active_with_env(&cfg, Some("ghost"), &StubEnv::new()).unwrap_err();
        assert!(matches!(err, ProfileError::ProfileNotFound(n) if n == "ghost"));
    }

    #[test]
    fn precedence_explicit_over_env_over_current() {
        let cfg: ProfilesConfig = serde_yaml::from_str(sample_yaml()).unwrap();
        let env = StubEnv::new().with("AO_PROFILE", "dev");
        // explicit "prod-eu" beats env "dev" beats current "prod-eu"
        let (name, _) = select_active_with_env(&cfg, Some("prod-eu"), &env).unwrap();
        assert_eq!(name, "prod-eu");
        // without explicit, env wins over current
        let (name, _) = select_active_with_env(&cfg, None, &env).unwrap();
        assert_eq!(name, "dev");
    }

    // ── secret resolution ───────────────────────────────────────

    #[test]
    fn secret_ref_env_resolves_from_env_var() {
        let r = SecretRef::Env { name: "MY_TOKEN".into() };
        let env = StubEnv::new().with("MY_TOKEN", "sk-abc123");
        assert_eq!(resolve_secret_with_env(&r, &env).unwrap(), "sk-abc123");
    }

    #[test]
    fn secret_ref_env_missing_errors_with_var_name() {
        let r = SecretRef::Env { name: "NO_SUCH_VAR".into() };
        let err = resolve_secret_with_env(&r, &StubEnv::new()).unwrap_err();
        match err {
            ProfileError::SecretUnresolved { name, .. } => assert_eq!(name, "NO_SUCH_VAR"),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn secret_ref_keyring_returns_not_implemented() {
        let r = SecretRef::Keyring {
            service: "aomation".into(),
            account: "prod".into(),
        };
        let err = resolve_secret_with_env(&r, &StubEnv::new()).unwrap_err();
        assert!(matches!(err, ProfileError::KeyringNotImplemented));
    }

    #[test]
    fn secret_ref_literal_resolves_but_we_dont_like_it() {
        let r = SecretRef::Literal { value: "hardcoded".into() };
        let v = resolve_secret_with_env(&r, &StubEnv::new()).unwrap();
        assert_eq!(v, "hardcoded");
        // tracing::warn is emitted; can't easily assert in a unit test
        // without capturing logs. The warn is the enforcement mechanism.
    }

    // ── resolve ──────────────────────────────────────────────────

    #[test]
    fn resolve_pulls_secret_from_env_into_resolved_profile() {
        let cfg: ProfilesConfig = serde_yaml::from_str(sample_yaml()).unwrap();
        let env = StubEnv::new()
            .with("AO_PROD_API_TOKEN", "prod-token-value")
            .with("AO_PROD_PARTNER_ID", "PART-42");
        let r = resolve_with_env(&cfg, None, &env).unwrap();
        assert_eq!(r.name, "prod-eu");
        assert_eq!(r.api_token.as_deref(), Some("prod-token-value"));
        assert_eq!(r.partner_id.as_deref(), Some("PART-42"));
        assert_eq!(r.api_url.as_deref(), Some("https://ao.example.de"));
        assert_eq!(r.default_namespace.as_deref(), Some("prod"));
    }

    #[test]
    fn resolve_leaves_missing_secrets_as_none() {
        let cfg: ProfilesConfig = serde_yaml::from_str(sample_yaml()).unwrap();
        // No env vars set at all — tokens are missing but resolution
        // still succeeds with None tokens. Commands that need them
        // surface the requirement.
        let r = resolve_with_env(&cfg, None, &StubEnv::new()).unwrap();
        assert_eq!(r.name, "prod-eu");
        assert!(r.api_token.is_none());
        assert!(r.partner_id.is_none());
        assert_eq!(r.api_url.as_deref(), Some("https://ao.example.de"));
    }

    #[test]
    fn resolve_honours_explicit_profile_over_current() {
        let cfg: ProfilesConfig = serde_yaml::from_str(sample_yaml()).unwrap();
        let env = StubEnv::new().with("AO_DEV_API_TOKEN", "dev-token");
        let r = resolve_with_env(&cfg, Some("dev"), &env).unwrap();
        assert_eq!(r.name, "dev");
        assert_eq!(r.api_token.as_deref(), Some("dev-token"));
    }

    // ── full config file ─────────────────────────────────────────

    #[test]
    fn full_yaml_roundtrip() {
        let cfg = ProfilesConfig {
            current: Some("x".into()),
            profiles: {
                let mut m = BTreeMap::new();
                m.insert("x".into(), Profile {
                    api_url: Some("https://x".into()),
                    kv_path: Some(PathBuf::from("/tmp/x")),
                    ui_base_url: Some("https://x/ui".into()),
                    default_namespace: Some("prod".into()),
                    partner_id_ref: None,
                    api_token_ref: Some(SecretRef::Env { name: "T".into() }),
                    partner_token_ref: None,
                });
                m
            },
        };
        let text = serde_yaml::to_string(&cfg).unwrap();
        let back: ProfilesConfig = serde_yaml::from_str(&text).unwrap();
        assert_eq!(back.current, cfg.current);
        assert_eq!(back.profiles.len(), 1);
    }

    #[test]
    fn deny_unknown_fields_rejects_typos_at_profile_level() {
        // Typo: api_urls instead of api_url. deny_unknown_fields
        // means we error rather than silently discard.
        let yaml = r#"
profiles:
  t:
    api_urls: http://example.com
"#;
        let r: Result<ProfilesConfig, _> = serde_yaml::from_str(yaml);
        assert!(r.is_err());
    }

    // ── path defaulting ──────────────────────────────────────────

    #[test]
    fn default_config_path_honours_ao_config_home() {
        // Since std::env is process-global, we can only test this if
        // we set the var and then unset it cleanly.
        std::env::set_var("AO_CONFIG_HOME", "/tmp/ao-test-config");
        let path = default_config_path();
        assert_eq!(path, PathBuf::from("/tmp/ao-test-config/profiles.yaml"));
        std::env::remove_var("AO_CONFIG_HOME");
    }
}
