//! # Deep-link URL construction
//!
//! Builds UI deep-link URLs from a profile's `ui_base_url` plus a
//! product + kind + namespace + name. Used by every AO plugin CLI
//! so the URL shape stays consistent across `aoctl-obsv`,
//! `aoctl-mftr`, future `aoctl-prot`, etc.
//!
//! ## Conventions
//!
//! The URL shape is `{base}/{product}/{kind}s/{namespace}/{name}`
//! — for example `https://ao.example.de/obsy/dashboards/default/mftr-partner-throughput`.
//!
//! This matches the convention Grafana, Dash0, and Perses all use:
//! a top-level product segment, a plural kind path, and a
//! namespace/name pair. Customers with a differently-routed UI can
//! (in a future enhancement) override the template via a new
//! profile field; today the convention is hardcoded and documented.
//!
//! ## Empty base URL
//!
//! When the profile has no `ui_base_url` configured, [`deep_link`]
//! returns `None` so callers can skip the "Open in UI:" line.
//! Nothing is worse than a printed URL that's just `/obsy/...`.

use serde::{Deserialize, Serialize};

/// Inputs to a deep-link construction.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeepLinkInput<'a> {
    /// Profile's `ui_base_url`, e.g. `"https://ao.example.de"`.
    pub ui_base_url: Option<&'a str>,
    /// Short product code, e.g. `"obsy"`, `"mftr"`, `"prot"`.
    pub product: &'a str,
    /// Resource kind in singular form, e.g. `"dashboard"`.
    /// The URL pluralises it (`dashboards`).
    pub kind: &'a str,
    pub namespace: &'a str,
    pub name: &'a str,
}

/// Build a deep-link URL. Returns `None` when `ui_base_url` is
/// `None` or empty — callers should omit the URL line in that case.
///
/// Trailing slashes on `ui_base_url` are tolerated. The function
/// performs URL-safe escaping of segments via percent-encoding of
/// the reserved characters most likely to appear (space, slash,
/// question mark, hash). It does NOT do full RFC 3986 encoding —
/// Pluralize a kind for the URL path segment. Most AO kinds
/// pluralize by appending `s` (workflow → workflows, run → runs,
/// dashboard → dashboards). Kinds ending in a consonant+y use the
/// `y → ies` rule (policy → policies, factory → factories). This
/// keeps generated URLs readable without a full English-pluralizer.
///
/// Known irregular plurals that already exist in the AO model: none.
/// If one appears later (e.g. a kind called `person` with plural
/// `people`), add an explicit branch here rather than growing the
/// rule table.
fn pluralize_kind(kind: &str) -> String {
    let bytes = kind.as_bytes();
    if bytes.len() >= 2 {
        let last = bytes[bytes.len() - 1];
        let penult = bytes[bytes.len() - 2];
        let is_vowel = |c: u8| matches!(c, b'a' | b'e' | b'i' | b'o' | b'u');
        if last == b'y' && !is_vowel(penult) {
            // consonant + y → ies
            let mut s = kind[..kind.len() - 1].to_string();
            s.push_str("ies");
            return s;
        }
    }
    format!("{kind}s")
}

/// namespace and name in AO are already constrained to
/// alphanumerics + `-` + `.` via the manifest validator.
pub fn deep_link(input: &DeepLinkInput<'_>) -> Option<String> {
    let base = input.ui_base_url?;
    let base = base.trim_end_matches('/');
    if base.is_empty() {
        return None;
    }
    Some(format!(
        "{base}/{product}/{kind_plural}/{namespace}/{name}",
        base = base,
        product = input.product,
        kind_plural = pluralize_kind(input.kind),
        namespace = encode_path_segment(input.namespace),
        name = encode_path_segment(input.name),
    ))
}

/// Percent-encode a handful of reserved characters that could break
/// URL parsing. Intentionally minimal — manifest names are already
/// validated to be filename-safe, so the fuller RFC 3986 set isn't
/// needed. If a name somehow contains a `?` or `#` it gets encoded;
/// otherwise pass-through.
fn encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '?' => out.push_str("%3F"),
            '#' => out.push_str("%23"),
            '/' => out.push_str("%2F"),
            other => out.push(other),
        }
    }
    out
}

// ═══════════════════════════════════════════════════════════════════
// Tests
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    fn input(base: Option<&'static str>) -> DeepLinkInput<'static> {
        DeepLinkInput {
            ui_base_url: base,
            product: "obsy",
            kind: "dashboard",
            namespace: "default",
            name: "api-latency",
        }
    }

    #[test]
    fn builds_standard_url() {
        let u = deep_link(&input(Some("https://ao.example.de"))).unwrap();
        assert_eq!(u, "https://ao.example.de/obsy/dashboards/default/api-latency");
    }

    #[test]
    fn tolerates_trailing_slash_on_base() {
        let u = deep_link(&input(Some("https://ao.example.de/"))).unwrap();
        assert_eq!(u, "https://ao.example.de/obsy/dashboards/default/api-latency");
    }

    #[test]
    fn returns_none_when_base_is_none() {
        assert_eq!(deep_link(&input(None)), None);
    }

    #[test]
    fn returns_none_when_base_is_empty_string() {
        assert_eq!(deep_link(&input(Some(""))), None);
    }

    #[test]
    fn returns_none_when_base_is_only_slashes() {
        assert_eq!(deep_link(&input(Some("///"))), None);
    }

    #[test]
    fn pluralises_kind_path_segment() {
        let mut i = input(Some("https://ao.example.de"));
        i.kind = "rule";
        let u = deep_link(&i).unwrap();
        assert!(u.contains("/rules/"));
        i.kind = "view";
        let u = deep_link(&i).unwrap();
        assert!(u.contains("/views/"));
    }

    #[test]
    fn percent_encodes_space_in_name() {
        let mut i = input(Some("https://ao.example.de"));
        i.name = "hello world";
        let u = deep_link(&i).unwrap();
        assert!(u.ends_with("/hello%20world"));
    }

    #[test]
    fn percent_encodes_hash_and_question() {
        let mut i = input(Some("https://ao.example.de"));
        i.name = "a?b#c";
        let u = deep_link(&i).unwrap();
        assert!(u.ends_with("/a%3Fb%23c"));
    }

    #[test]
    fn product_segment_is_honoured() {
        let mut i = input(Some("https://ao.example.de"));
        i.product = "mftr";
        let u = deep_link(&i).unwrap();
        assert!(u.starts_with("https://ao.example.de/mftr/"));
    }

    #[test]
    fn namespace_appears_in_path() {
        let mut i = input(Some("https://ao.example.de"));
        i.namespace = "team-a";
        let u = deep_link(&i).unwrap();
        assert!(u.contains("/default/".to_string().replace("default", "team-a").as_str()));
        assert!(u.contains("/team-a/"));
    }

    #[test]
    fn pluralize_kind_appends_s_for_common_kinds() {
        assert_eq!(pluralize_kind("dashboard"), "dashboards");
        assert_eq!(pluralize_kind("run"), "runs");
        assert_eq!(pluralize_kind("workflow"), "workflows");
        assert_eq!(pluralize_kind("partner"), "partners");
    }

    #[test]
    fn pluralize_kind_uses_ies_for_consonant_y() {
        // These are the cases that `+ s` got wrong: consonant + y → ies.
        assert_eq!(pluralize_kind("policy"), "policies");
        assert_eq!(pluralize_kind("factory"), "factories");
        assert_eq!(pluralize_kind("category"), "categories");
    }

    #[test]
    fn pluralize_kind_keeps_vowel_y_regular() {
        // vowel + y → just append s (day → days, not daies).
        assert_eq!(pluralize_kind("day"), "days");
        assert_eq!(pluralize_kind("key"), "keys");
    }

    #[test]
    fn deep_link_pluralizes_policy_as_policies() {
        // Regression test for the bug that produced `/policys/`
        // before the pluralize_kind helper landed.
        let i = DeepLinkInput {
            ui_base_url: Some("https://ao.example.de"),
            product: "prot",
            kind: "policy",
            namespace: "default",
            name: "daily-etc",
        };
        let u = deep_link(&i).unwrap();
        assert_eq!(u, "https://ao.example.de/prot/policies/default/daily-etc");
    }
}
