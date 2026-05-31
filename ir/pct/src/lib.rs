//! # ir-pct — Vendor-neutral IR for within-pct-category migration
//!
//! When migrating between protect-vendor platforms (Commvault →
//! Rubrik, Cohesity → Veeam, etc.), the hard part isn't moving
//! data — it's migrating the accumulated operational knowledge:
//! policies, schedules, job configurations, workflow logic,
//! exclusion rules, retention tiers, error-handling chains.
//!
//! This crate defines a **vendor-neutral IR** that captures the
//! operational intent of any backup platform's configuration
//! without being tied to any one vendor's data model.
//!
//! ## Architecture
//!
//! ```text
//! Source vendor          Intermediate           Target
//! ─────────────          ────────────           ──────
//! Commvault  ──→ Extractor ──→ MigrationPlan ──→ Emitter ──→ Rubrik
//! Cohesity   ──→ Extractor ──→ MigrationPlan ──→ Emitter ──→ Veeam
//! Veeam      ──→ Extractor ──→ MigrationPlan ──→ Emitter ──→ ao-wge
//! ```
//!
//! ## Eight dimensions of a protection workflow
//!
//! Every backup/archive workflow, regardless of vendor, answers
//! these eight questions:
//!
//! 1. **What** is protected (assets: VMs, databases, filesystems, apps)
//! 2. **When** (schedule: cron + dependency triggers + exclusion windows)
//! 3. **How** (method: full/incremental/synthetic/snapshot + params)
//! 4. **Where** (targets: local/remote/cloud/tape, tiering rules)
//! 5. **How long** (retention: per-tier, per-copy, regulatory vs operational)
//! 6. **What if it fails** (error handling: retry, escalation, alt path)
//! 7. **Who cares** (notification: success/failure/warning, recipients)
//! 8. **What validates it** (verification: restore test, checksum, mount-scan)
//!
//! The IR captures all eight dimensions with enough fidelity to
//! reconstruct the workflow on any target platform — or to emit
//! an ao-wge workflow definition that orchestrates the target
//! platform's API directly.

#![forbid(unsafe_code)]

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ─── Top-level container ────────────────────────────────────────

/// A complete migration plan extracted from a source vendor.
/// Contains everything needed to recreate the operational
/// configuration on a target platform.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationPlan {
    /// Source vendor identifier.
    /// Stable id of the source backup-system (e.g.
    /// "veeam_data_platform", "cohesity_dataprotect"). String in
    /// place of the dropped `VendorId` enum.
    pub source_vendor: String,
    /// When this plan was extracted.
    pub extracted_at: DateTime<Utc>,
    /// The protection policies to migrate.
    pub policies: Vec<ProtectionPolicy>,
    /// Standalone schedules (not embedded in a policy).
    #[serde(default)]
    pub schedules: Vec<Schedule>,
    /// Orchestration workflows (pre/post scripts, conditional
    /// branching, multi-stage verification chains).
    #[serde(default)]
    pub workflows: Vec<Workflow>,
    /// Storage targets / repositories / media agents.
    #[serde(default)]
    pub storage_targets: Vec<StorageTarget>,
    /// Operational notes extracted from the source (exclusion
    /// reasons, change-log comments, admin annotations).
    #[serde(default)]
    pub notes: Vec<MigrationNote>,
}

// ─── Backup-system identity ─────────────────────────────────────

// `VendorId` (closed enum: Commvault, Cohesity, Veeam, Rubrik,
// Networker, SpectrumProtect, NetBackup, Avamar, Arcserve, Datto,
// Acronis, Druva, BackupExec, StoreOnce, AoWge, Custom(String)) was
// dropped in Phase 3.4 of the asset-unification arc. Backup-system
// identity now lives as a `String` id (e.g. "veeam_data_platform",
// "cohesity_dataprotect", "commvault_complete") referenced by
// `source_vendor` / `target_vendor`. Rich metadata
// (system_name, vendor company, product_type="protection_suite", …)
// lives in the asset graph — operators add it via
// `/etc/ao/registries/backup_products.yml`.
//
// Note on naming: the dropped enum was named `VendorId` but its
// variants were SYSTEM names (Veeam Data Platform, Cohesity
// DataProtect, …), not vendor companies. The string field is named
// `source_vendor` / `target_vendor` for serde back-compat with
// existing IR YAML files; conceptually it carries the system id.

// ─── Dimension 1: What is protected ─────────────────────────────

/// A protection policy — the central unit of backup configuration.
/// Vendors call this: subclient (Commvault), protection group
/// (Cohesity), backup job (Veeam), SLA domain (Rubrik).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtectionPolicy {
    /// Vendor-native ID (for traceability back to source).
    pub source_id: String,
    /// Human-readable name.
    pub name: String,
    /// What this policy protects.
    pub assets: Vec<ProtectedAsset>,
    /// When backups run.
    pub schedule: Schedule,
    /// How backups are taken.
    pub method: BackupMethod,
    /// Where backups are stored (may be tiered).
    pub targets: Vec<StorageTargetRef>,
    /// How long backups are kept.
    pub retention: RetentionSpec,
    /// What happens on failure.
    #[serde(default)]
    pub error_handling: ErrorHandling,
    /// Who gets notified.
    #[serde(default)]
    pub notifications: Vec<Notification>,
    /// How backups are verified.
    #[serde(default)]
    pub verification: Vec<VerificationStep>,
    /// Vendor-specific properties that don't map to the IR.
    #[serde(default)]
    pub vendor_props: BTreeMap<String, String>,
}

/// An asset under protection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtectedAsset {
    pub asset_type: ProtectedAssetType,
    /// Identifier (hostname, VM name, database SID, path, etc.).
    pub identifier: String,
    /// Include/exclude filters.
    #[serde(default)]
    pub includes: Vec<String>,
    #[serde(default)]
    pub excludes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectedAssetType {
    VirtualMachine,
    PhysicalHost,
    Database,
    Filesystem,
    Application,
    KubernetesNamespace,
    CloudAccount,
    NasShare,
}

// ─── Dimension 2: When ──────────────────────────────────────────

/// When a protection operation runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Schedule {
    /// Vendor-native ID.
    #[serde(default)]
    pub source_id: String,
    /// Cron-like expression (or vendor-specific if not translatable).
    pub frequency: ScheduleFrequency,
    /// Time windows where backups must NOT run.
    #[serde(default)]
    pub exclusion_windows: Vec<TimeWindow>,
    /// Dependency: this schedule starts only after another completes.
    #[serde(default)]
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScheduleFrequency {
    /// Standard cron expression.
    Cron { expression: String },
    /// Every N minutes/hours.
    Interval { minutes: u32 },
    /// Continuous (CDP / continuous data protection).
    Continuous,
    /// Triggered by an external event (file arrival, API call).
    EventDriven { event_type: String },
    /// Vendor-specific expression that couldn't be translated.
    /// `vendor` is the stable backup-system id.
    VendorNative { expression: String, vendor: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeWindow {
    /// Day-of-week mask (0=Sun..6=Sat). Empty = all days.
    #[serde(default)]
    pub days: Vec<u8>,
    /// Start time (HH:MM in 24h).
    pub start: String,
    /// End time (HH:MM in 24h).
    pub end: String,
    /// Reason for the exclusion (e.g. "quarter-end processing").
    #[serde(default)]
    pub reason: Option<String>,
}

// ─── Dimension 3: How ───────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupMethod {
    pub method_type: BackupMethodType,
    /// Pre-backup commands (quiesce, VSS, application-consistent).
    #[serde(default)]
    pub pre_scripts: Vec<Script>,
    /// Post-backup commands (unquiesce, cleanup).
    #[serde(default)]
    pub post_scripts: Vec<Script>,
    /// Vendor-specific method parameters.
    #[serde(default)]
    pub params: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupMethodType {
    Full,
    Incremental,
    Differential,
    SyntheticFull,
    Snapshot,
    ContinuousDataProtection,
    LogBackup,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Script {
    pub command: String,
    #[serde(default)]
    pub timeout_secs: Option<u32>,
    #[serde(default)]
    pub fail_on_error: bool,
}

// ─── Dimension 4: Where ─────────────────────────────────────────

/// Reference to a storage target by ID.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageTargetRef {
    pub target_id: String,
    /// Copy number in a tiered scheme (1 = primary, 2 = secondary).
    #[serde(default = "default_one")]
    pub copy_number: u32,
    /// Tiering rule (immediate, after N days, etc.).
    #[serde(default)]
    pub tier_after_days: Option<u32>,
}

fn default_one() -> u32 { 1 }

/// A storage target / repository / media agent / vault.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageTarget {
    pub source_id: String,
    pub name: String,
    pub target_type: StorageTargetType,
    /// Capacity / utilization if available from source.
    #[serde(default)]
    pub capacity_bytes: Option<u64>,
    #[serde(default)]
    pub used_bytes: Option<u64>,
    #[serde(default)]
    pub vendor_props: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageTargetType {
    DiskRepository,
    DeduplicationPool,
    TapeLibrary,
    CloudObjectStore,
    NasTarget,
    ApplianceLocal,
}

// ─── Dimension 5: How long ──────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionSpec {
    /// Per-copy retention rules.
    pub rules: Vec<RetentionRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionRule {
    /// Which copy this applies to (1 = primary).
    #[serde(default = "default_one")]
    pub copy_number: u32,
    /// Retain for this many days.
    pub retain_days: u32,
    /// Whether this is a regulatory/compliance retention.
    #[serde(default)]
    pub regulatory: bool,
    /// Regulatory tag (e.g. "GDPR", "SEC 17a-4", "GoBD").
    #[serde(default)]
    pub compliance_tag: Option<String>,
}

// ─── Dimension 6: What if it fails ──────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ErrorHandling {
    /// Number of automatic retries.
    #[serde(default)]
    pub retry_count: u32,
    /// Delay between retries (minutes).
    #[serde(default)]
    pub retry_delay_minutes: u32,
    /// Escalation action if all retries fail.
    #[serde(default)]
    pub escalation: Option<EscalationAction>,
    /// Alternative workflow path on failure.
    #[serde(default)]
    pub fallback_workflow_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EscalationAction {
    /// Open a ticket in an ITSM system.
    CreateTicket { system: String, template: String },
    /// Send an alert to a channel.
    Alert { channel: String, message: String },
    /// Run a remediation script.
    RunScript { command: String },
}

// ─── Dimension 7: Who cares ─────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Notification {
    pub trigger: NotificationTrigger,
    pub channel: NotificationChannel,
    pub recipients: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationTrigger {
    Success,
    Failure,
    Warning,
    SlaViolation,
    RetryExhausted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationChannel {
    Email,
    Slack,
    Teams,
    PagerDuty,
    Webhook,
    Snmp,
}

// ─── Dimension 8: What validates it ─────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationStep {
    pub method: VerificationMethod,
    /// Run verification after every backup, or on a schedule.
    #[serde(default)]
    pub frequency: Option<ScheduleFrequency>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationMethod {
    /// Mount the backup and scan filesystem structure.
    MountAndScan,
    /// Boot a VM from the backup (Veeam SureBackup style).
    BootTest,
    /// Verify checksums / Merkle tree integrity.
    ChecksumVerify,
    /// Restore to a sandbox and run application-level checks.
    SandboxRestore,
    /// Query the database to verify consistency (DBCC, pg_isready).
    DatabaseConsistencyCheck,
}

// ─── Orchestration workflows ────────────────────────────────────

/// A multi-step orchestration workflow extracted from the source.
/// This captures the conditional branching, retry logic, and
/// multi-stage chains that go beyond simple schedule + policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workflow {
    pub source_id: String,
    pub name: String,
    pub steps: Vec<WorkflowStep>,
    #[serde(default)]
    pub vendor_props: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowStep {
    pub step_id: String,
    pub action: WorkflowAction,
    /// Steps that must complete before this one starts.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Condition for execution (e.g. "previous step succeeded").
    #[serde(default)]
    pub condition: Option<StepCondition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkflowAction {
    /// Run a protection policy.
    RunPolicy { policy_id: String },
    /// Execute a script.
    RunScript { command: String, timeout_secs: Option<u32> },
    /// Wait for an event or duration.
    Wait { duration_minutes: Option<u32>, event: Option<String> },
    /// Send a notification.
    Notify { channel: NotificationChannel, message: String },
    /// Vendor-specific action that couldn't be translated.
    /// `vendor` is the stable backup-system id.
    VendorNative { vendor: String, action_type: String, params: BTreeMap<String, String> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StepCondition {
    PreviousSucceeded,
    PreviousFailed,
    Expression { expr: String },
}

// ─── Migration notes ────────────────────────────────────────────

/// Operational knowledge extracted from the source that doesn't
/// fit neatly into the structured IR — admin comments, exclusion
/// reasons, change-log entries, known issues.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationNote {
    /// What this note relates to (policy ID, schedule ID, etc.).
    pub related_to: String,
    pub category: NoteCategory,
    pub text: String,
    #[serde(default)]
    pub source_timestamp: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteCategory {
    ExclusionReason,
    ChangeLog,
    KnownIssue,
    AdminAnnotation,
    ComplianceNote,
}

// ─── Extractor / Emitter traits ─────────────────────────────────

/// Trait for vendor-specific extractors.
/// Each extractor reads a source vendor's configuration and
/// produces a `MigrationPlan`.
pub trait MigrationExtractor: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Extract a complete migration plan from the source.
    fn extract(&self) -> Result<MigrationPlan, Self::Error>;

    /// Source backup-system id (e.g. "veeam_data_platform").
    /// String in place of the dropped `VendorId` enum.
    fn vendor(&self) -> String;
}

/// Trait for vendor-specific emitters.
/// Each emitter takes a `MigrationPlan` and produces
/// configuration for a target platform (or ao-wge YAML).
pub trait MigrationEmitter: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Emit the migration plan to the target.
    fn emit(&self, plan: &MigrationPlan) -> Result<EmitOutcome, Self::Error>;

    /// Target backup-system id.
    fn vendor(&self) -> String;
}

/// Result of emitting a migration plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmitOutcome {
    pub target_vendor: String,
    pub policies_emitted: usize,
    pub schedules_emitted: usize,
    pub workflows_emitted: usize,
    /// Items that couldn't be translated (semantic gaps).
    #[serde(default)]
    pub untranslatable: Vec<UntranslatableItem>,
    /// Items that were translated with loss of fidelity.
    #[serde(default)]
    pub lossy_translations: Vec<LossyTranslation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UntranslatableItem {
    pub source_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LossyTranslation {
    pub source_id: String,
    pub what_was_lost: String,
    pub recommendation: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_plan_round_trips() {
        let plan = MigrationPlan {
            source_vendor: "commvault_complete".into(),
            extracted_at: Utc::now(),
            policies: vec![ProtectionPolicy {
                source_id: "CV-POL-001".into(),
                name: "Daily Oracle Backup".into(),
                assets: vec![ProtectedAsset {
                    asset_type: ProtectedAssetType::Database,
                    identifier: "ORCL_PROD".into(),
                    includes: vec!["*".into()],
                    excludes: vec![],
                }],
                schedule: Schedule {
                    source_id: "CV-SCH-001".into(),
                    frequency: ScheduleFrequency::Cron {
                        expression: "0 2 * * *".into(),
                    },
                    exclusion_windows: vec![],
                    depends_on: vec![],
                },
                method: BackupMethod {
                    method_type: BackupMethodType::Incremental,
                    pre_scripts: vec![],
                    post_scripts: vec![],
                    params: BTreeMap::new(),
                },
                targets: vec![StorageTargetRef {
                    target_id: "DISK-01".into(),
                    copy_number: 1,
                    tier_after_days: None,
                }],
                retention: RetentionSpec {
                    rules: vec![RetentionRule {
                        copy_number: 1,
                        retain_days: 90,
                        regulatory: true,
                        compliance_tag: Some("GoBD".into()),
                    }],
                },
                error_handling: ErrorHandling {
                    retry_count: 3,
                    retry_delay_minutes: 15,
                    escalation: Some(EscalationAction::CreateTicket {
                        system: "ServiceNow".into(),
                        template: "backup-failure".into(),
                    }),
                    fallback_workflow_id: None,
                },
                notifications: vec![Notification {
                    trigger: NotificationTrigger::Failure,
                    channel: NotificationChannel::Email,
                    recipients: vec!["dba-team@example.com".into()],
                }],
                verification: vec![VerificationStep {
                    method: VerificationMethod::DatabaseConsistencyCheck,
                    frequency: None,
                }],
                vendor_props: BTreeMap::new(),
            }],
            schedules: vec![],
            workflows: vec![],
            storage_targets: vec![StorageTarget {
                source_id: "DISK-01".into(),
                name: "Primary Disk Library".into(),
                target_type: StorageTargetType::DeduplicationPool,
                capacity_bytes: Some(100_000_000_000_000),
                used_bytes: Some(65_000_000_000_000),
                vendor_props: BTreeMap::new(),
            }],
            notes: vec![MigrationNote {
                related_to: "CV-POL-001".into(),
                category: NoteCategory::ExclusionReason,
                text: "/tmp excluded: caused 40% dedup ratio drop in 2024".into(),
                source_timestamp: None,
            }],
        };

        let json = serde_json::to_string_pretty(&plan).unwrap();
        let back: MigrationPlan = serde_json::from_str(&json).unwrap();
        assert_eq!(back.source_vendor, "commvault_complete");
        assert_eq!(back.policies.len(), 1);
        assert_eq!(back.policies[0].name, "Daily Oracle Backup");
        assert_eq!(back.storage_targets.len(), 1);
        assert_eq!(back.notes.len(), 1);
    }

    #[test]
    fn all_vendor_ids_serialize() {
        // VendorId enum was dropped in Phase 3.4; the IR carries
        // backup-system identity as a String id. This test now
        // exercises that the ids round-trip cleanly through JSON.
        let vendors = vec![
            "commvault_complete", "cohesity_dataprotect", "veeam_data_platform",
            "rubrik_security_cloud", "networker", "spectrum_protect",
            "net_backup", "avamar", "ao_wge",
        ];
        for v in vendors {
            let s = v.to_string();
            let json = serde_json::to_string(&s).unwrap();
            let back: String = serde_json::from_str(&json).unwrap();
            assert_eq!(back, s);
        }
    }

    #[test]
    fn emit_outcome_tracks_semantic_gaps() {
        let outcome = EmitOutcome {
            target_vendor: "rubrik_security_cloud".into(),
            policies_emitted: 15,
            schedules_emitted: 12,
            workflows_emitted: 3,
            untranslatable: vec![UntranslatableItem {
                source_id: "CV-WF-007".into(),
                reason: "Rubrik SLA domains cannot express conditional branching".into(),
            }],
            lossy_translations: vec![LossyTranslation {
                source_id: "CV-POL-003".into(),
                what_was_lost: "Pre-backup Oracle quiesce script".into(),
                recommendation: "Configure Rubrik pre-script manually or use ao-wge orchestration".into(),
            }],
        };
        let json = serde_json::to_string(&outcome).unwrap();
        let back: EmitOutcome = serde_json::from_str(&json).unwrap();
        assert_eq!(back.untranslatable.len(), 1);
        assert_eq!(back.lossy_translations.len(), 1);
    }
}
