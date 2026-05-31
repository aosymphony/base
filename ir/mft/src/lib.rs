//! # ir-mft — Managed-File-Transfer migration IR.
//!
//! Vendor-neutral transfer-flow + schedule + partner-binding model.
//! Per-product `tfm/mft/<vendor>/` crates lift their native grammar
//! (Axway STFL, Cleo arbiter, IBM SFG community + business-process
//! XML, Stonebranch UDM, GoAnywhere project XML, ...) into this IR;
//! lower direction emits back to a target vendor.
//!
//! ## Scope of this IR
//!
//! Models the **cross-vendor structure** common to all MFT tools:
//!
//! * **Partner** — trading partner identity (a remote system the
//!   local MFT engine sends-to or receives-from). Carries one or
//!   more `ProtocolEndpoint`s (the partner can be reached over SFTP
//!   AND AS2, for example).
//! * **Route** — paired-partner transfer template: producer +
//!   consumer + filename pattern + delivery protocol.
//! * **Schedule** — cron + route binding for time-driven transfers.
//!
//! Out of scope (handled in follow-up arcs):
//!
//! * **Mailboxes / virtual folders** — vendor-specific concept;
//!   most operators model these as Partner endpoints.
//! * **Pre/post-processing scripts** — Stonebranch action triggers,
//!   GoAnywhere project tasks; round-trip via `additional_props`
//!   today.
//! * **Credentials** — secret material is NEVER in the IR; only
//!   handle references (`ssh_key_ref`, `cert_alias`).
//!
//! ## Why tfm-owned (not wge-owned)
//!
//! MFT workflows are partner-scoped (the receiver's identity +
//! protocol envelope is load-bearing) and have transfer-state
//! semantics distinct from job-scheduler triggers, so no wge
//! engine fits. Companion to `ir-obs` (observability),
//! (observability).

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

/// Root of the MFT IR — collected partners + routes + schedules
/// from one or more vendor sources.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct MftIr {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partners: Vec<Partner>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<Route>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedules: Vec<Schedule>,
}

/// A trading partner — a remote system that sends-to or receives-from
/// the local MFT engine. Maps to: SFG community/partner, Axway
/// trading-partner, Cleo Conduit partner, Stonebranch UDM agent,
/// GoAnywhere resource.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Partner {
    /// Canonical id — must be unique within the IR. Use the vendor's
    /// stable handle (SFG: `name`; Axway: `partnerId`).
    pub name: String,
    /// Human-readable display name; falls back to `name` if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Vendor-specific community / tenant scope. SFG: `communityName`;
    /// Stonebranch: business unit; Axway: domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub community: Option<String>,
    /// Producer / Consumer / Both — directional capability.
    #[serde(default)]
    pub role: PartnerRole,
    /// Where the partner can be reached (one Partner can host
    /// multiple endpoints — SFTP for prod transfers + HTTPS for
    /// monitoring callbacks etc.).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protocols: Vec<ProtocolEndpoint>,
    /// Status — vendor-managed lifecycle state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// Vendor-specific attributes that don't fit the IR shape.
    /// Round-trips losslessly within a single vendor; lossy across
    /// vendors. Keys SHOULD be namespaced by vendor (`sfg.unique_id`,
    /// `axway.community_grade`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub additional_props: BTreeMap<String, IrValue>,
}

/// Directional role of a partner relative to the local MFT engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartnerRole {
    /// Sends files INTO the local engine.
    Producer,
    /// Receives files FROM the local engine.
    Consumer,
    /// Bidirectional.
    Both,
    /// Role unknown / not yet classified — neutral default.
    Unknown,
}

impl Default for PartnerRole {
    fn default() -> Self { PartnerRole::Unknown }
}

/// One reachable endpoint on a partner. A partner can have multiple
/// (e.g. SFTP for prod data + HTTPS for status callbacks).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProtocolEndpoint {
    /// Protocol identifier — open vocabulary. Common values:
    /// `sftp`, `ftp`, `ftps`, `https`, `as2`, `as4`, `pesit`,
    /// `oftp2`, `mq`, `s3`.
    pub protocol: String,
    /// Hostname or IP. May be empty for protocols that route via
    /// a hub (AS2 over a VAN).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// TCP port. None = protocol default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Username for the protocol session. NEVER carries the
    /// password — secrets are out-of-band.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Reference to the credential vault entry — opaque string.
    /// Format: `<vault>:<id>` (e.g. `vault:sftp-key-acme`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_ref: Option<String>,
    /// Other protocol-specific knobs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub additional_props: BTreeMap<String, IrValue>,
}

/// Paired-partner transfer template. Producer sends file matching
/// `source_pattern`; engine routes to consumer using
/// `delivery_protocol`; file lands at `target_pattern`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub name: String,
    pub producer: String,        // Partner.name
    pub consumer: String,        // Partner.name
    pub source_pattern: String,  // glob: /inbox/*.csv
    pub target_pattern: String,  // glob: /outbox/${date}/${filename}
    /// Which of the consumer's `protocols[]` to deliver via.
    pub delivery_protocol: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub additional_props: BTreeMap<String, IrValue>,
}

/// Time-driven trigger for a Route. Cron is the universal expression
/// even though some vendors expose richer scheduling primitives;
/// vendor-specific extras land in `additional_props`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    pub name: String,
    pub cron: String,
    pub route_name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub additional_props: BTreeMap<String, IrValue>,
}

/// IR-internal value type. Same shape + semantics as
/// `IrValue` — portable JSON-like subset (mirrors the IrValue pattern used in other tfm IRs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IrValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Seq(Vec<IrValue>),
    Map(BTreeMap<String, IrValue>),
}

impl Default for IrValue {
    fn default() -> Self { IrValue::Null }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("not yet implemented")]
    NotImplemented,
    #[error("mft ir decode: {0}")]
    Decode(String),
    #[error("mft ir encode: {0}")]
    Encode(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_through_serde_json() {
        let p = Partner {
            name: "ACME_CORP".into(),
            display_name: Some("Acme Corporation".into()),
            community: Some("default".into()),
            role: PartnerRole::Producer,
            protocols: vec![ProtocolEndpoint {
                protocol: "sftp".into(),
                host: "sftp.acme.example".into(),
                port: Some(22),
                user: Some("acme-svc".into()),
                credential_ref: Some("vault:sftp-key-acme".into()),
                ..Default::default()
            }],
            status: Some("ACTIVE".into()),
            additional_props: BTreeMap::new(),
        };
        let r = Route {
            name: "acme-inbound-csv".into(),
            producer: "ACME_CORP".into(),
            consumer: "INTERNAL_FINANCE".into(),
            source_pattern: "/inbox/*.csv".into(),
            target_pattern: "/finance/{date}/{filename}".into(),
            delivery_protocol: "sftp".into(),
            ..Default::default()
        };
        let s = Schedule {
            name: "every-15-min".into(),
            cron: "*/15 * * * *".into(),
            route_name: "acme-inbound-csv".into(),
            ..Default::default()
        };
        let ir = MftIr {
            partners: vec![p],
            routes: vec![r],
            schedules: vec![s],
        };
        let json = serde_json::to_string(&ir).unwrap();
        let back: MftIr = serde_json::from_str(&json).unwrap();
        assert_eq!(ir, back);
    }

    #[test]
    fn empty_optional_fields_dont_serialise() {
        let ir = MftIr {
            partners: vec![Partner {
                name: "x".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let json = serde_json::to_string(&ir).unwrap();
        assert!(!json.contains("routes"));
        assert!(!json.contains("schedules"));
        assert!(!json.contains("display_name"));
        assert!(!json.contains("protocols"));
    }

    #[test]
    fn partner_role_serialises_snake_case() {
        let ir = MftIr {
            partners: vec![Partner {
                name: "x".into(), role: PartnerRole::Both, ..Default::default()
            }],
            ..Default::default()
        };
        let json = serde_json::to_string(&ir).unwrap();
        assert!(json.contains(r#""role":"both""#), "got: {json}");
    }
}
