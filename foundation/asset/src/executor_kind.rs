//! Where to execute a shell-out command — the serializable
//! configuration counterpart to the runtime `CommandExecutor`
//! trait that lives in the extractor crates.
//!
//! `HttpServiceAuth` is to HTTP-API discoverers what
//! `ExecutorKind` is to shell-based discoverers (psql / virsh /
//! pvesh / pwsh / kubectl / mysqldump). The Config in a product
//! crate carries an `executor: ExecutorKind` field that says
//! WHERE to run the command; the discoverer's runtime Request
//! struct carries `&dyn CommandExecutor` resolved from that
//! `ExecutorKind` by the caller.
//!
//! ## Distinct from `HttpServiceAuth`
//!
//! `HttpServiceAuth` is auth for an HTTP service. `ExecutorKind`
//! is a location/transport for command execution; auth (DSN
//! password, kubeconfig context, SSH key, etc.) is encoded in
//! the surrounding vendor-native fields, not in this enum.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Where to execute a shell-out command.
///
/// `Custom { kind_id, params }` is the escape hatch for bespoke
/// executors the operator supplies a runtime impl for.
/// `#[non_exhaustive]` so future built-ins are additive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExecutorKind {
    /// Local subprocess on the AO agent host. Default.
    Local,
    /// SSH to a remote host.
    Ssh {
        host: String,
        user: String,
        #[serde(default = "default_ssh_port")]
        port: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key_path: Option<String>,
    },
    /// Sudo-wrapped local subprocess.
    Sudo { user: String },
    /// Container exec (`docker exec` / `podman exec` / `kubectl exec`).
    Container {
        /// `"docker"` / `"podman"` / `"kubectl"`.
        runtime: String,
        /// Container id, pod name, etc.
        target: String,
        /// Kubernetes namespace; ignored for docker/podman.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        namespace: Option<String>,
    },
    /// Operator-defined executor — `kind_id` selects an impl
    /// registered at runtime; `params` are passed through.
    Custom {
        kind_id: String,
        #[serde(default)]
        params: BTreeMap<String, String>,
    },
}

fn default_ssh_port() -> u16 { 22 }

impl Default for ExecutorKind {
    fn default() -> Self { ExecutorKind::Local }
}

impl ExecutorKind {
    /// Stable string id of the executor backend (matches serde
    /// snake-case for built-ins; passes through `kind_id` for
    /// `Custom`).
    pub fn id(&self) -> String {
        match self {
            Self::Local => "local".into(),
            Self::Ssh { .. } => "ssh".into(),
            Self::Sudo { .. } => "sudo".into(),
            Self::Container { .. } => "container".into(),
            Self::Custom { kind_id, .. } => kind_id.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_local() {
        assert_eq!(ExecutorKind::default(), ExecutorKind::Local);
        assert_eq!(ExecutorKind::default().id(), "local");
    }

    #[test]
    fn ids_match_snake_case() {
        let local = ExecutorKind::Local;
        let ssh = ExecutorKind::Ssh {
            host: "h".into(), user: "u".into(), port: 22, key_path: None,
        };
        let sudo = ExecutorKind::Sudo { user: "root".into() };
        let cont = ExecutorKind::Container {
            runtime: "docker".into(), target: "abc".into(), namespace: None,
        };
        let custom = ExecutorKind::Custom { kind_id: "winrm".into(), params: BTreeMap::new() };
        assert_eq!(local.id(), "local");
        assert_eq!(ssh.id(), "ssh");
        assert_eq!(sudo.id(), "sudo");
        assert_eq!(cont.id(), "container");
        assert_eq!(custom.id(), "winrm");
    }

    #[test]
    fn round_trips_through_serde() {
        let cases = vec![
            ExecutorKind::Local,
            ExecutorKind::Ssh {
                host: "host.example".into(),
                user: "discover".into(),
                port: 2222,
                key_path: Some("/etc/ao/keys/discover.pem".into()),
            },
            ExecutorKind::Sudo { user: "ao-discover".into() },
            ExecutorKind::Container {
                runtime: "kubectl".into(),
                target: "agent-xyz".into(),
                namespace: Some("ao-system".into()),
            },
            ExecutorKind::Custom {
                kind_id: "winrm".into(),
                params: [("auth".into(), "ntlm".into())].into_iter().collect(),
            },
        ];
        for c in cases {
            let j = serde_json::to_string(&c).unwrap();
            let back: ExecutorKind = serde_json::from_str(&j).unwrap();
            assert_eq!(back, c);
        }
    }

    #[test]
    fn ssh_port_defaults_to_22() {
        let c: ExecutorKind = serde_json::from_str(
            r#"{"kind":"ssh","host":"h","user":"u"}"#
        ).unwrap();
        match c {
            ExecutorKind::Ssh { port, .. } => assert_eq!(port, 22),
            _ => panic!("expected ssh"),
        }
    }
}
