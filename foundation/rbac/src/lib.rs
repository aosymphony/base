//! # rbac — Role-based access control for AO Platform
//!
//! Provides fine-grained authorization across all five products
//! (dsc, pct, obs, mft, foundation) with multi-tenancy, LDAP/AD
//! integration, and audit logging.
//!
//! ## Permission model
//!
//! ```text
//! User → [Role] → [Permission] → {product}:{resource}:{action}
//!                                   │
//! Tenant ─────────────────────── scopes everything
//! ```
//!
//! ## Built-in roles
//!
//! | Role | Description | Scope |
//! |------|-------------|-------|
//! | `platform_admin` | Full access to everything | Global |
//! | `tenant_admin` | Full access within a tenant | Tenant |
//! | `backup_operator` | Start/monitor/cancel backup/restore jobs | pct |
//! | `backup_viewer` | View backup status and reports | pct |
//! | `discovery_operator` | Run discovery scans | dsc |
//! | `discovery_viewer` | View discovery results | dsc |
//! | `transfer_operator` | Start/monitor file transfers | mft |
//! | `observer` | View dashboards, alerts, metrics | obs |
//! | `auditor` | View audit logs across all products | Global |
//!
//! ## Permission format
//!
//! `{product}:{resource}:{action}`
//!
//! Examples:
//! - `pct:backup:create` — start a backup job
//! - `pct:backup:read` — view backup status
//! - `pct:restore:create` — start a restore
//! - `dsc:scan:create` — start a discovery scan
//! - `dsc:asset:read` — view discovered assets
//! - `mft:transfer:create` — start a file transfer
//! - `obs:dashboard:read` — view dashboards
//! - `obs:alert:write` — create/modify alert rules
//! - `*:*:*` — platform admin wildcard

#![forbid(unsafe_code)]

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

// ─── Errors ─────────────────────────────────────────────────────

#[derive(Debug, Error)]
pub enum RbacError {
    #[error("access denied: {user} lacks {permission}")]
    AccessDenied { user: String, permission: String },
    #[error("user not found: {0}")]
    UserNotFound(String),
    #[error("role not found: {0}")]
    RoleNotFound(String),
    #[error("tenant not found: {0}")]
    TenantNotFound(String),
    #[error("invalid permission format: {0}")]
    InvalidPermission(String),
    #[error("auth backend: {0}")]
    AuthBackend(String),
}

pub type RbacResult<T> = Result<T, RbacError>;

// ─── Core types ─────────────────────────────────────────────────

/// A permission in the format `product:resource:action`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Permission(pub String);

impl Permission {
    pub fn new(product: &str, resource: &str, action: &str) -> Self {
        Self(format!("{product}:{resource}:{action}"))
    }

    pub fn wildcard() -> Self {
        Self("*:*:*".into())
    }

    /// Parse into (product, resource, action).
    pub fn parts(&self) -> RbacResult<(&str, &str, &str)> {
        let parts: Vec<&str> = self.0.split(':').collect();
        if parts.len() != 3 {
            return Err(RbacError::InvalidPermission(self.0.clone()));
        }
        Ok((parts[0], parts[1], parts[2]))
    }

    /// Check if this permission matches another (with wildcard support).
    pub fn matches(&self, required: &Permission) -> bool {
        if self.0 == "*:*:*" { return true; }
        if self.0 == required.0 { return true; }
        let Ok((sp, sr, sa)) = self.parts() else { return false };
        let Ok((rp, rr, ra)) = required.parts() else { return false };
        (sp == "*" || sp == rp)
            && (sr == "*" || sr == rr)
            && (sa == "*" || sa == ra)
    }
}

/// A role with a set of permissions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Role {
    pub name: String,
    pub description: String,
    pub permissions: BTreeSet<Permission>,
    /// Whether this is a built-in role (cannot be deleted).
    #[serde(default)]
    pub builtin: bool,
}

/// A user identity.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub user_id: String,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub roles: BTreeSet<String>,
    pub tenant_id: String,
    #[serde(default)]
    pub disabled: bool,
    pub created_at: DateTime<Utc>,
    pub last_login: Option<DateTime<Utc>>,
    /// Authentication source.
    pub auth_source: AuthSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthSource {
    Local,
    Ldap,
    ActiveDirectory,
    Oidc,
    Saml,
}

/// A tenant (organizational unit for multi-tenancy).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tenant {
    pub tenant_id: String,
    pub name: String,
    #[serde(default)]
    pub disabled: bool,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub quota: TenantQuota,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TenantQuota {
    /// Max protected data in bytes (0 = unlimited).
    pub max_protected_bytes: u64,
    /// Max users (0 = unlimited).
    pub max_users: u32,
    /// Max concurrent backup jobs (0 = unlimited).
    pub max_concurrent_jobs: u32,
}

// ─── RBAC store ─────────────────────────────────────────────────

/// In-memory RBAC store (production would use PostgreSQL).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RbacStore {
    pub users: BTreeMap<String, User>,
    pub roles: BTreeMap<String, Role>,
    pub tenants: BTreeMap<String, Tenant>,
}

impl RbacStore {
    pub fn new() -> Self {
        let mut store = Self::default();
        store.seed_builtin_roles();
        store.seed_default_tenant();
        store
    }

    fn seed_builtin_roles(&mut self) {
        let roles = vec![
            ("platform_admin", "Full platform access", vec![Permission::wildcard()]),
            ("tenant_admin", "Full access within tenant", vec![
                Permission::new("pct", "*", "*"),
                Permission::new("dsc", "*", "*"),
                Permission::new("obs", "*", "*"),
                Permission::new("mft", "*", "*"),
            ]),
            ("backup_operator", "Backup and restore operations", vec![
                Permission::new("pct", "backup", "create"),
                Permission::new("pct", "backup", "read"),
                Permission::new("pct", "backup", "cancel"),
                Permission::new("pct", "restore", "create"),
                Permission::new("pct", "restore", "read"),
                Permission::new("pct", "job", "read"),
            ]),
            ("backup_viewer", "View backup status", vec![
                Permission::new("pct", "backup", "read"),
                Permission::new("pct", "restore", "read"),
                Permission::new("pct", "job", "read"),
            ]),
            ("discovery_operator", "Run discovery scans", vec![
                Permission::new("dsc", "scan", "create"),
                Permission::new("dsc", "scan", "read"),
                Permission::new("dsc", "asset", "read"),
                Permission::new("dsc", "conflict", "read"),
            ]),
            ("discovery_viewer", "View discovery results", vec![
                Permission::new("dsc", "asset", "read"),
                Permission::new("dsc", "conflict", "read"),
            ]),
            ("transfer_operator", "File transfer operations", vec![
                Permission::new("mft", "transfer", "create"),
                Permission::new("mft", "transfer", "read"),
                Permission::new("mft", "transfer", "cancel"),
                Permission::new("mft", "partner", "read"),
                Permission::new("mft", "audit", "read"),
            ]),
            ("observer", "View dashboards and alerts", vec![
                Permission::new("obs", "dashboard", "read"),
                Permission::new("obs", "alert", "read"),
                Permission::new("obs", "metric", "read"),
            ]),
            ("auditor", "View audit logs", vec![
                Permission::new("pct", "audit", "read"),
                Permission::new("dsc", "audit", "read"),
                Permission::new("mft", "audit", "read"),
                Permission::new("obs", "audit", "read"),
            ]),
        ];

        for (name, desc, perms) in roles {
            self.roles.insert(name.into(), Role {
                name: name.into(),
                description: desc.into(),
                permissions: perms.into_iter().collect(),
                builtin: true,
            });
        }
    }

    fn seed_default_tenant(&mut self) {
        self.tenants.insert("default".into(), Tenant {
            tenant_id: "default".into(),
            name: "Default Tenant".into(),
            disabled: false,
            created_at: Utc::now(),
            quota: TenantQuota::default(),
        });
    }

    /// Check if a user has a specific permission.
    pub fn check_permission(&self, user_id: &str, required: &Permission) -> RbacResult<()> {
        let user = self.users.get(user_id)
            .ok_or_else(|| RbacError::UserNotFound(user_id.into()))?;

        if user.disabled {
            return Err(RbacError::AccessDenied {
                user: user_id.into(),
                permission: required.0.clone(),
            });
        }

        for role_name in &user.roles {
            if let Some(role) = self.roles.get(role_name) {
                for perm in &role.permissions {
                    if perm.matches(required) {
                        return Ok(());
                    }
                }
            }
        }

        Err(RbacError::AccessDenied {
            user: user_id.into(),
            permission: required.0.clone(),
        })
    }

    /// Get all effective permissions for a user.
    pub fn effective_permissions(&self, user_id: &str) -> RbacResult<BTreeSet<Permission>> {
        let user = self.users.get(user_id)
            .ok_or_else(|| RbacError::UserNotFound(user_id.into()))?;
        let mut perms = BTreeSet::new();
        for role_name in &user.roles {
            if let Some(role) = self.roles.get(role_name) {
                perms.extend(role.permissions.iter().cloned());
            }
        }
        Ok(perms)
    }

    pub fn add_user(&mut self, user: User) {
        self.users.insert(user.user_id.clone(), user);
    }

    pub fn add_role(&mut self, role: Role) {
        self.roles.insert(role.name.clone(), role);
    }

    pub fn add_tenant(&mut self, tenant: Tenant) {
        self.tenants.insert(tenant.tenant_id.clone(), tenant);
    }

    pub fn assign_role(&mut self, user_id: &str, role_name: &str) -> RbacResult<()> {
        if !self.roles.contains_key(role_name) {
            return Err(RbacError::RoleNotFound(role_name.into()));
        }
        let user = self.users.get_mut(user_id)
            .ok_or_else(|| RbacError::UserNotFound(user_id.into()))?;
        user.roles.insert(role_name.into());
        Ok(())
    }

    pub fn revoke_role(&mut self, user_id: &str, role_name: &str) -> RbacResult<()> {
        let user = self.users.get_mut(user_id)
            .ok_or_else(|| RbacError::UserNotFound(user_id.into()))?;
        user.roles.remove(role_name);
        Ok(())
    }
}

// ─── Audit entry ────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessAuditEntry {
    pub timestamp: DateTime<Utc>,
    pub user_id: String,
    pub tenant_id: String,
    pub permission: String,
    pub granted: bool,
    pub resource: Option<String>,
    pub source_ip: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_store() -> RbacStore {
        let mut store = RbacStore::new();
        store.add_user(User {
            user_id: "admin-1".into(),
            username: "admin".into(),
            display_name: "Admin User".into(),
            email: Some("admin@example.com".into()),
            roles: ["platform_admin".into()].into(),
            tenant_id: "default".into(),
            disabled: false,
            created_at: Utc::now(),
            last_login: None,
            auth_source: AuthSource::Local,
        });
        store.add_user(User {
            user_id: "op-1".into(),
            username: "operator".into(),
            display_name: "Backup Operator".into(),
            email: None,
            roles: ["backup_operator".into()].into(),
            tenant_id: "default".into(),
            disabled: false,
            created_at: Utc::now(),
            last_login: None,
            auth_source: AuthSource::Ldap,
        });
        store.add_user(User {
            user_id: "viewer-1".into(),
            username: "viewer".into(),
            display_name: "Read-Only".into(),
            email: None,
            roles: ["backup_viewer".into()].into(),
            tenant_id: "default".into(),
            disabled: false,
            created_at: Utc::now(),
            last_login: None,
            auth_source: AuthSource::ActiveDirectory,
        });
        store
    }

    #[test]
    fn builtin_roles_exist() {
        let store = RbacStore::new();
        assert!(store.roles.contains_key("platform_admin"));
        assert!(store.roles.contains_key("backup_operator"));
        assert!(store.roles.contains_key("discovery_operator"));
        assert!(store.roles.contains_key("transfer_operator"));
        assert!(store.roles.contains_key("observer"));
        assert!(store.roles.contains_key("auditor"));
        assert_eq!(store.roles.len(), 9);
    }

    #[test]
    fn platform_admin_has_wildcard() {
        let store = test_store();
        let perm = Permission::new("pct", "backup", "create");
        assert!(store.check_permission("admin-1", &perm).is_ok());
    }

    #[test]
    fn admin_can_do_anything() {
        let store = test_store();
        let perms = vec![
            Permission::new("pct", "backup", "create"),
            Permission::new("dsc", "scan", "create"),
            Permission::new("mft", "transfer", "create"),
            Permission::new("obs", "alert", "write"),
        ];
        for p in &perms {
            assert!(store.check_permission("admin-1", p).is_ok(), "admin should have {}", p.0);
        }
    }

    #[test]
    fn operator_can_backup() {
        let store = test_store();
        assert!(store.check_permission("op-1", &Permission::new("pct", "backup", "create")).is_ok());
        assert!(store.check_permission("op-1", &Permission::new("pct", "restore", "create")).is_ok());
    }

    #[test]
    fn operator_cannot_discover() {
        let store = test_store();
        assert!(store.check_permission("op-1", &Permission::new("dsc", "scan", "create")).is_err());
    }

    #[test]
    fn viewer_can_read_not_create() {
        let store = test_store();
        assert!(store.check_permission("viewer-1", &Permission::new("pct", "backup", "read")).is_ok());
        assert!(store.check_permission("viewer-1", &Permission::new("pct", "backup", "create")).is_err());
    }

    #[test]
    fn unknown_user_rejected() {
        let store = test_store();
        assert!(store.check_permission("nobody", &Permission::new("pct", "backup", "read")).is_err());
    }

    #[test]
    fn disabled_user_rejected() {
        let mut store = test_store();
        store.users.get_mut("op-1").unwrap().disabled = true;
        assert!(store.check_permission("op-1", &Permission::new("pct", "backup", "create")).is_err());
    }

    #[test]
    fn assign_and_revoke_role() {
        let mut store = test_store();
        store.assign_role("viewer-1", "discovery_viewer").unwrap();
        assert!(store.check_permission("viewer-1", &Permission::new("dsc", "asset", "read")).is_ok());
        store.revoke_role("viewer-1", "discovery_viewer").unwrap();
        assert!(store.check_permission("viewer-1", &Permission::new("dsc", "asset", "read")).is_err());
    }

    #[test]
    fn effective_permissions() {
        let store = test_store();
        let perms = store.effective_permissions("op-1").unwrap();
        assert!(perms.contains(&Permission::new("pct", "backup", "create")));
        assert!(!perms.contains(&Permission::new("dsc", "scan", "create")));
    }

    #[test]
    fn wildcard_matching() {
        let wild = Permission::new("pct", "*", "*");
        assert!(wild.matches(&Permission::new("pct", "backup", "create")));
        assert!(wild.matches(&Permission::new("pct", "restore", "read")));
        assert!(!wild.matches(&Permission::new("dsc", "scan", "create")));
    }

    #[test]
    fn permission_format() {
        let p = Permission::new("pct", "backup", "create");
        assert_eq!(p.0, "pct:backup:create");
        let (product, resource, action) = p.parts().unwrap();
        assert_eq!(product, "pct");
        assert_eq!(resource, "backup");
        assert_eq!(action, "create");
    }

    #[test]
    fn store_serializes() {
        let store = test_store();
        let json = serde_json::to_string(&store).unwrap();
        let back: RbacStore = serde_json::from_str(&json).unwrap();
        assert_eq!(back.users.len(), 3);
        assert_eq!(back.roles.len(), 9);
    }

    #[test]
    fn default_tenant_exists() {
        let store = RbacStore::new();
        assert!(store.tenants.contains_key("default"));
    }
}
