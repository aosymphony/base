//! Credential type vocabulary — shared kinds used across discovery,
//! workflow-engine integration, and connection-profile management.
//!
//! [`CredentialKind`] enumerates the credential MECHANISMS the
//! platform recognises. Previously declared independently in each
//! workflow-discovery crate (CA WLA + ActiveBatch had near-identical
//! copies, differing only in `SshKey` vs the generic `Key`); now
//! consolidated as the single canonical definition.
//!
//! The variant set is the union of what every consumer needs:
//! `UserPassword` + `SshKey` + `ApiKey` + `Certificate` + `OAuth2`.
//! The previous `Key` variant from ActiveBatch maps to `ApiKey` —
//! ActiveBatch's "Key" was for pre-shared / API keys, distinct from
//! SSH private keys.

use serde::{Deserialize, Serialize};

/// Credential mechanism — what kind of secret a connection /
/// credential profile carries.
///
/// Open-extension shape: the closed enum covers the five mechanisms
/// AO ships native handling for. Bespoke mechanisms can be modelled
/// at the asset metadata level (a per-credential `auth_method` string
/// in the asset's `attributes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    /// Username + password.
    UserPassword,
    /// SSH private key (file or in-memory). Distinct from `ApiKey` —
    /// SSH keys are public/private keypairs used for SSH auth.
    SshKey,
    /// Pre-shared / API key — opaque token used as bearer credential.
    /// Maps from ActiveBatch's "Key" variant (which was generic).
    ApiKey,
    /// X.509 certificate (TLS client cert, code-signing cert, etc.).
    Certificate,
    /// OAuth 2.0 token / refresh-token credential.
    OAuth2,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_kind_serde_round_trip() {
        for c in [
            CredentialKind::UserPassword,
            CredentialKind::SshKey,
            CredentialKind::ApiKey,
            CredentialKind::Certificate,
            CredentialKind::OAuth2,
        ] {
            let j = serde_json::to_string(&c).unwrap();
            let back: CredentialKind = serde_json::from_str(&j).unwrap();
            assert_eq!(back, c);
        }
    }

    #[test]
    fn credential_kind_snake_case_serde() {
        assert_eq!(serde_json::to_string(&CredentialKind::UserPassword).unwrap(), "\"user_password\"");
        assert_eq!(serde_json::to_string(&CredentialKind::SshKey).unwrap(), "\"ssh_key\"");
        assert_eq!(serde_json::to_string(&CredentialKind::ApiKey).unwrap(), "\"api_key\"");
        assert_eq!(serde_json::to_string(&CredentialKind::Certificate).unwrap(), "\"certificate\"");
        assert_eq!(serde_json::to_string(&CredentialKind::OAuth2).unwrap(), "\"o_auth2\"");
    }
}
