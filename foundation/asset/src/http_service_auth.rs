//! HTTP / API service authentication — discriminated union with
//! typed payloads.
//!
//! Replaces 15 near-identical `*Auth` enums that lived independently
//! in every workflow-discoverer crate (Airflow, Control-M, Automic,
//! IWA, HCL, Stonebranch, Autosys, CA WLA, Tidal, ActiveBatch, Flux,
//! Redwood, ANOW, OpenText OO + AC). All 15 had near-identical Basic
//! / Bearer / Kerberos / ApiKey / OAuth2 / Saml / Ldap variants —
//! one canonical declaration covers every case.
//!
//! Distinct from [`crate::credential::CredentialKind`]:
//!
//! * `CredentialKind` is a TYPE TAG — "what mechanism does this
//!   credential use?" — used in catalogue / asset-graph contexts.
//! * `HttpServiceAuth` is a VALUE — carries the actual user /
//!   password / token / certificate to authenticate with. Used by
//!   discoverers / extractors / emitters to make API calls.
//!
//! ## Where it's used
//!
//! Workflow-engine discoverers building HTTP requests against the
//! engine's REST API (Airflow `/api/v1`, Control-M REST, IWA REST,
//! …). Future MFT discoverers and cloud-API discoverers should also
//! use this rather than declaring per-engine variants.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Authentication value for HTTP / API service calls.
///
/// `Custom { kind_id, params }` is the escape hatch for bespoke /
/// proprietary auth schemes the operator supplies a runtime
/// implementation for. `#[non_exhaustive]` so future built-ins are
/// additive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HttpServiceAuth {
    /// HTTP Basic auth (RFC 7617). `realm` is an optional
    /// vendor-defined sub-scope — Automic uses it for
    /// "department", Stonebranch for "domain", others may use
    /// "tenant" / "organisation". Empty / absent for vendors that
    /// don't multiplex.
    Basic {
        user: String,
        password: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        realm: Option<String>,
    },
    /// Bearer token (RFC 6750) — typically a JWT or opaque API
    /// token. Used by cloud-managed services (Astronomer, MWAA,
    /// Composer for Airflow; Cloud Composer; ANOW; etc.).
    Bearer { token: String },
    /// Kerberos / SPNEGO (RFC 4559). Enterprise installs with a
    /// domain controller and keytab/ticket-cache integration.
    Kerberos { service_principal: String },
    /// Pre-shared / API key. Header-based opaque token, distinct
    /// from Bearer in that it's typically static (no refresh) and
    /// often passed in a non-Authorization header.
    ApiKey { key: String },
    /// OAuth 2.0 client-credentials or authorization-code flow.
    OAuth2 {
        client_id: String,
        client_secret: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refresh_token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        access_token: Option<String>,
    },
    /// SAML 2.0 assertion (typically used in SSO contexts).
    /// Currently only Redwood ships a SAML-native discoverer.
    Saml { assertion: String },
    /// LDAP bind (user + password + domain). Stonebranch uses this
    /// natively; some other engines support LDAP via an auth
    /// gateway.
    Ldap {
        user: String,
        password: String,
        domain: String,
    },
    /// Deployment-defined auth scheme. `kind_id` names the scheme
    /// (e.g. `vendor_token_v3`, `mtls_with_pin`, `siwa`); `params`
    /// carries arbitrary key/value pairs the operator-supplied
    /// auth handler interprets.
    Custom {
        kind_id: String,
        #[serde(default)]
        params: BTreeMap<String, String>,
    },
}

impl HttpServiceAuth {
    /// Stable string id of the auth scheme (matches serde-snake-
    /// case for built-ins, passes through `kind_id` for `Custom`).
    pub fn id(&self) -> String {
        match self {
            Self::Basic { .. } => "basic".into(),
            Self::Bearer { .. } => "bearer".into(),
            Self::Kerberos { .. } => "kerberos".into(),
            Self::ApiKey { .. } => "api_key".into(),
            Self::OAuth2 { .. } => "oauth2".into(),
            Self::Saml { .. } => "saml".into(),
            Self::Ldap { .. } => "ldap".into(),
            Self::Custom { kind_id, .. } => kind_id.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_matches_snake_case() {
        let basic = HttpServiceAuth::Basic { user: "u".into(), password: "p".into(), realm: None };
        assert_eq!(basic.id(), "basic");
        let bearer = HttpServiceAuth::Bearer { token: "t".into() };
        assert_eq!(bearer.id(), "bearer");
        let custom = HttpServiceAuth::Custom { kind_id: "siwa".into(), params: BTreeMap::new() };
        assert_eq!(custom.id(), "siwa");
    }

    #[test]
    fn basic_realm_optional() {
        // Automic uses realm for "department"; most vendors don't.
        let no_realm = HttpServiceAuth::Basic { user: "u".into(), password: "p".into(), realm: None };
        let with_realm = HttpServiceAuth::Basic { user: "u".into(), password: "p".into(), realm: Some("HR".into()) };
        let j_no = serde_json::to_string(&no_realm).unwrap();
        let j_with = serde_json::to_string(&with_realm).unwrap();
        // realm absent should be skipped from output
        assert!(!j_no.contains("realm"));
        assert!(j_with.contains("\"realm\":\"HR\""));
    }

    #[test]
    fn round_trips_through_serde() {
        let cases = vec![
            HttpServiceAuth::Basic { user: "u".into(), password: "p".into(), realm: None },
            HttpServiceAuth::Bearer { token: "t".into() },
            HttpServiceAuth::Kerberos { service_principal: "HTTP/host@REALM".into() },
            HttpServiceAuth::ApiKey { key: "k".into() },
            HttpServiceAuth::OAuth2 {
                client_id: "c".into(),
                client_secret: "s".into(),
                refresh_token: Some("r".into()),
                access_token: None,
            },
            HttpServiceAuth::Saml { assertion: "a".into() },
            HttpServiceAuth::Ldap { user: "u".into(), password: "p".into(), domain: "d".into() },
            HttpServiceAuth::Custom { kind_id: "siwa".into(), params: BTreeMap::new() },
        ];
        for c in cases {
            let j = serde_json::to_string(&c).unwrap();
            let back: HttpServiceAuth = serde_json::from_str(&j).unwrap();
            assert_eq!(back, c);
        }
    }
}
