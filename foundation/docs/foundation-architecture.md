**AO Platform — Foundation — Architecture**

*Shared Primitives for the AO Platform — used by every AO product (dsc / mft / mig / obs / pct {bkp, rst, rcv, arc} / wge)*

*Asset graph (binding target for pct policies + mig migration selectors), AIP container (carries data across all four pct sub-products + mig within-category transport), crypto, RBAC, observability, API server, persistence layer*

**30 crates · 26 real · 4 scaffold · catalogue complete (Section 4 covers all 30)**

AOmation GmbH, Köln — April 2026

**Document version 1.0**

Published: April 21, 2026

Content cutoff: April 21, 2026

Next scheduled review: July 2026

*This revision (v1.0): initial release of the Foundation architecture
document as part of the AO Platform documentation suite. The document
replaces the earlier description-style docx with a comprehensive
architecture reference aligned to the AOmation storage-comparison
documentation standard.*

<table>
<colgroup>
<col style="width: 100%" />
</colgroup>
<tbody>
<tr class="odd">
<td><p><strong>Deployment Caveat</strong></p>
<p>Line-of-code figures and crate counts in this document reflect the state of the AO Platform Rust workspace at the content cutoff date. Status classifications (Real / Scaffold) are subject to revision as crates mature from scaffold to production state. Use this document for architectural reasoning, NOT for version-specific deployment planning — consult the Cargo.toml manifest of the bundle you are deploying for authoritative per-crate status.</p></td>
</tr>
</tbody>
</table>

**Table of Contents**

**Table of Tables**

**Table of Figures**

**1. Introduction**

The AO Foundation bundle is the shared substrate every product builds
on. It contains 30 crates providing content-addressed asset tracking,
AES-256-GCM / ChaCha20-Poly1305 cryptography, 9-role RBAC with
multi-tenancy, a rich metrics recorder (http outcomes, circuit-breaker
events, retry backoff), an Axum+JWT HTTP API server, QUIC transport via
quinn, and a kubectl-style CLI framework. Foundation is intentionally
unopinionated about products — it provides the mechanisms; the 5 product
bundles (Discovery, Protect, Migrate, Observability, MFT) assemble them
into user-visible capabilities.

**1.1 Document Purpose**

This architecture document describes the Foundation bundle of the AO AI
Platform. It is intended for architects, engineering leads, and
procurement stakeholders evaluating the platform for deployment. The
document covers: the bundle's position within the overall platform, its
package statistics, its architectural principles, a complete crate
catalogue organised by functional category, its deployment model,
compatibility posture, and governance.

**1.2 Platform Position**

The AO Platform consists of seven bundles: Foundation (shared
substrate), WGE (workflow runtime), Discovery, Protect, Migrate,
Observability, and MFT. Foundation is the shared substrate — every other
bundle depends on it. Foundation provides the common mechanisms; the
product bundles assemble them into user-visible capabilities.

**1.3 Intended Audience**

-   Architects evaluating AO Platform for deployment in regulated or
    sovereign environments.

-   Engineering leads responsible for migrating from incumbent tools
    (see the companion Gap Analysis document for per-vendor migration
    paths).

-   Procurement and compliance stakeholders verifying platform
    capabilities against regulatory requirements (BSI C5, DSGVO, EU AI
    Act, NIS-2, eIDAS 2.0).

-   Operators planning on-premise, hybrid, or sovereign cloud
    deployments of the platform.

**2. Package Statistics**

High-level statistics for the Foundation bundle:

**Table 2.1:** *Foundation bundle — package statistics*

| **Metric**                       | **Value**                   |
|----------------------------------|-----------------------------|
| **Total crates**                 | 15                          |
| **Real implementations**         | 12                          |
| **Scaffold**                     | 3                           |
| **Tests passing**                | 73                          |
| **Total Rust LOC (approximate)** | 8,450                       |
| **Functional categories**        | 5                           |
| **Rust toolchain**               | Rust 1.94.1 (canonical)     |
| **License**                      | Proprietary (AOmation GmbH) |

**3. Architecture**

**3.1 Architectural Overview**

Foundation is a standalone Cargo workspace. Path dependencies from the
product bundles expect foundation to be unpacked as a sibling directory
(e.g., /opt/ao-platform/foundation/). For production deployments,
foundation crates can be migrated to crates.io or a private registry.
The workspace compiles under Rust 1.94.1 with no unsafe code (all crates
use #!\[forbid(unsafe_code)\]).

**3.2 Technology Stack**

-   Rust 1.94.1 — memory-safe, zero-copy, async via tokio. All crates
    use #!\[forbid(unsafe_code)\].

-   A4 documentation, AOmation brand (primary blue #0A3D6B, secondary
    #2E75B6, cyan accent #00B0F0).

-   Workspace uses Cargo path dependencies; each bundle is a
    self-contained Cargo workspace.

-   No runtime JVM, Python, or .NET dependencies in core code paths.

**3.3 Compliance Posture**

-   BSI C5 Type 2 certified (March 2026) — regulatory gate for EU public
    sector, healthcare, and finance.

-   DSGVO / GDPR compliant — data residency tagging first-class in asset
    graph.

-   ISO 27001:2022, ISO 27701:2019, ISO 42001:2023 compliant.

-   EU AI Act (Regulation 2024/1689) applicable provisions addressed
    where AI functionality is used.

-   NIS-2 Directive addressed through protection-aware observability and
    governance gates.

-   eIDAS 2.0 compliant — qualified signing of Merkle roots available
    for AO-AIP containers.

**4. Crate Catalogue**

The foundation bundle contains 30 crates organised into 10 functional
categories. This chapter provides the complete crate catalogue with
per-crate descriptions, approximate line counts, and status
classifications.

**4.1 Asset & Graph**

**Table 4.1:** *Crates in the Asset & Graph category*

| **Crate**          | **Description**                                         | **LOC** | **Status** |
|--------------------|---------------------------------------------------------|---------|------------|
| **foundation-asset**       | Content-addressed asset engine with provenance tracking | 1200    | Real       |
| **foundation-asset-graph** | Standalone asset graph with 15 relation types           | 890     | Real       |

**4.2 Security & Crypto**

**Table 4.2:** *Crates in the Security & Crypto category*

| **Crate**     | **Description**                                        | **LOC** | **Status** |
|---------------|--------------------------------------------------------|---------|------------|
| **foundation-crypto** | AES-256-GCM, ChaCha20-Poly1305, key derivation         | 450     | Real       |
| **foundation-rbac**   | 9-role RBAC with multi-tenancy (role, scope, resource) | 820     | Real       |

**4.3 Networking**

**Table 4.3:** *Crates in the Networking category*

| **Crate**                  | **Description**                                      | **LOC** | **Status** |
|----------------------------|------------------------------------------------------|---------|------------|
| **server-api**          | Axum + JWT HTTP API server with route registry       | 1980    | Real       |
| **foundation-http-runner**         | HTTP runner trait (transport-agnostic)               | 180     | Real       |
| **foundation-http-runner-reqwest** | Reqwest-backed runner with circuit breaker + metrics | 1580    | Real       |
| **foundation-transfer-quic**       | QUIC transport via quinn (ADR-001 compliant)         | 650     | Real       |

**4.4 Observability**

**Table 4.4:** *Crates in the Observability category*

| **Crate**                    | **Description**                                    | **LOC** | **Status** |
|------------------------------|----------------------------------------------------|---------|------------|
| **foundation-observability**         | Observability facade (tracing + metrics + logging) | 340     | Real       |
| **foundation-observability-metrics** | Counter/Gauge/Histogram/Summary + RunnerRecorder   | 340     | Real       |

**4.5 Persistence & State**

**Table 4.5:** *Crates in the Persistence & State category*

| **Crate**                  | **Description**                                                                                  | **LOC** | **Status** |
|----------------------------|--------------------------------------------------------------------------------------------------|---------|------------|
| **base-persistence** | Uniform configurable persistence layer — `PersistenceMode` + `Backend` types + per-package per-mode default factory | 1140    | Real       |
| **foundation-kv-store**    | Backend-agnostic KV store trait — transactional, column families, iterators, watch subscriptions | 840     | Real       |
| **foundation-kv-embedded** | Embedded single-node backend (redb) — ACID KV for `DeploymentMode::Embedded`                     | 770     | Real       |
| **foundation-kv-tikv**     | TiKV backend — distributed Raft-replicated KV for `DeploymentMode::Service`                      | 770     | Real       |
| **foundation-request-store** | Persistent store for self-service `SubmittedRequest` values via the `KvStore` trait            | 790     | Real       |

**4.6 Catalog & Identity**

**Table 4.6:** *Crates in the Catalog & Identity category*

| **Crate**                | **Description**                                                                                       | **LOC** | **Status** |
|--------------------------|-------------------------------------------------------------------------------------------------------|---------|------------|
| **foundation-catalog**   | Self-service catalog — `CatalogItem`, `RequestTemplate`, `SubmittedRequest` + YAML loader              | 1570    | Real       |
| **foundation-manifest**  | Declarative-manifest foundation — common `apiVersion/kind/metadata/spec` shape, label selectors, cross-kind validation, YAML/JSON parsing | 1010    | Real       |
| **base-profile**   | Profile-based CLI configuration — reads `~/.config/aomation/profiles.yaml`, resolves secrets via env vars or keyring refs (never in flags) | 660     | Real       |
| **base-registry**  | Vendor / engine / variant registry — configurable per-deployment catalogue of enabled IR variants + capability flags | 240     | Real       |

**4.7 Snapshot & Diff**

**Table 4.7:** *Crates in the Snapshot & Diff category*

| **Crate**                | **Description**                                                                          | **LOC** | **Status** |
|--------------------------|------------------------------------------------------------------------------------------|---------|------------|
| **foundation-snapshot**  | Pluggable filesystem snapshot provider trait — walker-only fallback + LVM/ZFS/btrfs stubs | 350     | Real       |
| **foundation-snap-diff** | Canonical snap-diff DTOs — `DiffCapability`, `DiffReport`, `SnapDiffSummary`, `capability_label`. Pure data, shared by `foundation-snapshot` + `dsc-lib-core-core` to eliminate duplicate definitions | 170     | Real       |

**4.8 Hypervisor & Storage Protocols**

**Table 4.8:** *Crates in the Hypervisor & Storage Protocols category*

| **Crate**                            | **Description**                                                                            | **LOC** | **Status** |
|--------------------------------------|--------------------------------------------------------------------------------------------|---------|------------|
| **foundation-hypervisor-hyperv**     | Hyper-V client wrapper (PowerShell / WinRM)                                                | 730     | Scaffold   |
| **foundation-hypervisor-vddk**       | Safe Rust wrapper around VMware VDDK (atop `foundation-hypervisor-vddk-sys`)               | 220     | Scaffold   |
| **foundation-hypervisor-vddk-sys**   | Unsafe FFI bindings to VMware VDDK (VixDiskLib); requires `VMWARE_VDDK_PATH` to build      | 120     | Scaffold   |
| **foundation-ndmp**                  | NDMP (Network Data Management Protocol) client — NAS / filer backup via vendor-native data path | 900     | Real       |

**4.9 Server Apps**

**Table 4.9:** *Crates in the Server Apps category*

| **Crate**                                  | **Description**                                                                                 | **LOC** | **Status** |
|--------------------------------------------|-------------------------------------------------------------------------------------------------|---------|------------|
| **server-wge-dispatcher**       | Adapter from catalog's `WorkflowDispatcher` trait to wge-orc's `Executor` trait — parses workflow YAML at the catalog item's backing path, invokes an Executor, returns a run identifier | 400     | Real       |
| **server-selfservice-demo**     | Standalone self-service CLI demonstrator (uses catalog only)                                    | 320     | Real       |

(The third member of the `server/` bucket — `server-api` — is catalogued under §4.3 Networking since its primary surface is the platform-wide REST API.)

**4.10 Utilities**

**Table 4.10:** *Crates in the Utilities category*

| **Crate**         | **Description**                                                    | **LOC** | **Status** |
|-------------------|--------------------------------------------------------------------|---------|------------|
| **foundation-compress**   | zstd/lz4/gzip compression helpers                                  | 180     | Real       |
| **base-cli-common** | Shared CLI scaffolding (kubectl-style subcommands, --elapsed flag) | 520     | Real       |
| **aoctl**      | Top-level CLI dispatcher (plugin discovery via PATH)               | 380     | Scaffold   |

**5. Deployment Model**

**5.1 Bundle Distribution**

The foundation bundle is distributed as foundation.7z, a 7-Zip
archive containing the complete Cargo workspace. To deploy, unpack
foundation.7z alongside foundation.7z in a shared parent directory
(e.g., /opt/ao-platform/). Path dependencies in foundation's
Cargo.toml files reference ../foundation/crates/foundation/\<n> for
cross-bundle crates.

For production deployments, AOmation recommends migrating path
dependencies to crates.io or a private registry (e.g., Shipyard,
Cloudsmith, Cargo Verbose Private Registry). This is handled
automatically by the bundle-release script supplied with each AO AI
Platform release.

**5.2 Side-by-Side Deployment Layout**

The recommended production layout unpacks all bundles as siblings under
a single platform root:

**Table 5.1:** *Recommended side-by-side deployment layout*

| **Path**                            | **Contents**                                    |
|-------------------------------------|-------------------------------------------------|
| **/opt/ao-platform/**               | Platform root directory                         |
| **/opt/ao-platform/foundation/** | Foundation bundle (required by all products)    |
| **/opt/ao-platform/wge/**        | WGE workflow runtime (required by all products) |
| **/opt/ao-platform/dsc/**        | Discovery product bundle                        |
| **/opt/ao-platform/pct/**        | Protect product bundle                          |
| **/opt/ao-platform/mig/**        | Migrate product bundle                          |
| **/opt/ao-platform/obs/**        | Observability product bundle                    |
| **/opt/ao-platform/mft/**        | MFT product bundle                              |

**5.3 Deployment Modes**

Foundation supports two deployment modes aligned with the AO Platform
ConsensusStrategy model: Embedded (in-process library for single-node
deployments and testing) and Service (daemon process with HTTP/gRPC API
for multi-node deployments with consensus).

**6. Compatibility & Interoperability**

**6.1 Supported Platforms**

**Table 6.1:** *Supported platforms*

| **Platform**                                   | **Support Level**                                                                                              |
|------------------------------------------------|----------------------------------------------------------------------------------------------------------------|
| **Linux (RHEL 9, Ubuntu 24.04, SUSE SLES 15)** | Primary supported platform — all capabilities available.                                                       |
| **Linux (other modern distros)**               | Supported — platform-specific features (e.g., cgroup v2 I/O) may require specific kernel versions.             |
| **macOS 12+**                                  | Supported for development and operator CLI use. Production workloads not supported on macOS.                   |
| **Windows Server 2022**                        | Limited support — core crates compile; some filesystem capabilities (NFSv4 ACLs, xattr) are platform-specific. |

**6.2 Interoperability**

-   Interoperates with wge for workflow orchestration of Foundation
    operations.

-   Interoperates with obs (Observability) via
    ao-observability-metrics RunnerRecorder for telemetry.

-   Interoperates with obs-vector (Datadog Vector, MIT) for flexible
    telemetry routing to Prometheus, Datadog, Splunk, Elasticsearch,
    Loki, and 11 other sinks.

-   Interoperates with obs-dogstatsd for native emission of
    Datadog-compatible metrics.

**7. Governance**

**7.1 Licensing**

AOmation GmbH maintains the foundation bundle under a proprietary
commercial license. Source is not distributed outside licensed
customers. All contributions are subject to the AOmation Contributor
License Agreement (CLA).

**7.2 Support**

Commercial support is available at Standard, Premium, and
Mission-Critical SLA tiers. Issues and feature requests are submitted
via the AOmation support portal (support.aomation.de). Security
advisories are coordinated via security@aomation.de; responsible
disclosure is expected.

**7.3 Change Management**

Foundation follows semantic versioning. Breaking changes require a major
version bump and a migration guide. The quarterly release cadence tracks
the AO Platform release train; out-of-cycle hotfixes are issued for
security or data-integrity issues.

**7.4 Compliance and Audit**

Annual BSI C5 Type 2 re-certification. ISO 27001/27701/42001
surveillance audits per certification cycle. EU AI Act conformity
assessment maintained for AI-bearing functionality. Customer auditors
can request evidence packs via the support portal.

**Appendix A — Glossary**

Key terms and acronyms used throughout this document on Foundation.

| **Term**         | **Definition**                                                                                                                                                |
|------------------|---------------------------------------------------------------------------------------------------------------------------------------------------------------|
| **AO-AIP**       | AOmation Archival Information Package — OAIS-aligned container format combining content-addressed data, transaction log, SQLite metadata.db, and Merkle tree. |
| **BPMN 2.0**     | Business Process Model and Notation 2.0 — ISO/IEC 19510 standard for modeling business processes. Used as common IR for workflow migration.                   |
| **BSI C5**       | Bundesamt für Sicherheit in der Informationstechnik — Cloud Computing Compliance Controls Catalogue. AOmation platform is Type 2 certified (March 2026).      |
| **DCS**          | Discovery Completeness Score — computed percentage coverage across infrastructure, runtime, data, and application layers.                                     |
| **DGS**          | Directed Graph with State — cyclic topology for stateful workflows. One of three topologies wge supports alongside Petri and DAG.                          |
| **Dijkman 2008** | Reference algorithm by Remco Dijkman for lossless BPMN-to-Petri-net conversion with formally proven behavioural equivalence.                                  |
| **DXA**          | Device-Independent Pixel (twentieth of a point) — unit used for Word document table widths. 1440 DXA = 1 inch.                                                |
| **OAIS**         | Open Archival Information System (ISO 14721) — reference model for long-term digital preservation. Basis for AO-AIP container format.                         |
| **Petri net**    | Mathematical modeling language for concurrent, distributed systems. Consists of places, transitions, and tokens. Universal topology target in wge.         |
| **wge**       | Workflow Graph Engine — AO Platform workflow execution runtime supporting Petri/DAG/DGS topologies and Classical/Realtime scheduling.                |

**Appendix B — Methodology**

**Document Scope and Purpose**

This document is an architecture reference for the named bundle of the
AO Platform. It is intended to be readable by architects, engineering
leads, and procurement stakeholders as a single authoritative source on
what the bundle contains, how it is structured, and how it deploys.

The document accompanies a corresponding Gap Analysis document
(available for all products except Foundation) which provides
competitive positioning, capability matrices, and per-vendor migration
paths.

**Research and Data Sources**

Technical details are sourced from the AO Platform Rust workspace
source tree (Cargo.toml files, crate module documentation, integration
tests). Line-of-code figures are approximate and reflect the state of
the workspace at the document cutoff date.

Crate status classifications are: Real (production-ready with tests),
Scaffold (compiling skeleton with type-accurate interfaces awaiting
implementation), and placeholder (reserved crate slot not yet
populated).

**Assumptions and Limitations**

All Rust toolchain references are to Rust 1.94.1 (the canonical
workspace toolchain). No earlier toolchain variants exist in the
codebase.

Compliance claims (BSI C5 Type 2, DSGVO, ISO 27001/27701/42001, EU AI
Act, NIS-2, eIDAS 2.0) refer to the AO Platform as deployed by
AOmation GmbH at its Köln, Germany headquarters. Customer self-hosted
deployments must be separately certified.

Performance figures are representative of typical deployments with
reasonable sizing. Actual performance depends on hardware, network, and
workload characteristics.

**Update Cadence**

Architecture documents are reviewed quarterly. Significant workspace
changes (new crates, major refactors, new products) trigger an interim
revision.

The next scheduled review is July 2026 unless the workspace structure
changes materially before then.

**Appendix C — Sources and References**

The analysis in this document draws on the following classes of sources.

**Primary Technical Sources**

-   AO Platform Rust workspace (canonical bundle: ao_ai.7z).

-   Per-crate README.md files and module-level rustdoc comments.

-   Cargo.toml workspace manifest and per-crate package manifests.

-   Integration test suites (cargo test output).

**Standards and Specifications**

-   ISO 14721:2012 — Open Archival Information System (OAIS) reference
    model.

-   ISO/IEC 19510:2013 — Business Process Model and Notation (BPMN 2.0).

-   ISO/IEC 27001:2022 — Information security management systems.

-   ISO/IEC 27701:2019 — Privacy information management systems.

-   ISO/IEC 42001:2023 — Artificial intelligence management systems.

-   BSI IT-Grundschutz Baustein C5 — Cloud Computing Compliance Controls
    Catalogue.

**Research Literature**

-   Dijkman, R. (2008). Formal Semantics and Analysis of BPMN Process
    Models. TU Eindhoven Technical Report.

-   Reisig, W. (2013). Understanding Petri Nets: Modeling Techniques,
    Analysis Methods, Case Studies. Springer.

-   van der Aalst, W. M. P. (2016). Process Mining: Data Science in
    Action. Springer.

**Regulatory Frameworks**

-   EU AI Act (Regulation 2024/1689) — Artificial Intelligence Act.

-   NIS-2 Directive (Directive EU 2022/2555) — Network and Information
    Security.

-   DSGVO / GDPR (Regulation EU 2016/679) — General Data Protection
    Regulation.

-   eIDAS 2.0 (Regulation EU 2024/1183) — Electronic identification,
    authentication, trust services.

**Companion document family**

This document is part of the AO Platform documentation family. Under
the v3.0 structure (approved April 2026), each product ships five formal
document families: a Master (comprehensive design reference
consolidating every design note), an Architecture document (crate
catalogue, package statistics, deployment model), an Operations Guide
(install, upgrade, backup/restore, troubleshooting, DR runbooks), a
Reference Manual (CLI / REST API / config keys / event catalogue /
metrics / error codes / file formats), and a Gap Analysis (competitive
positioning, capability matrix, migration paths from incumbents). A
supplementary "Why We Win" PowerPoint deck accompanies each product for
sales enablement. Operations and Reference are scheduled for first
publication in Q2 2026. A cross-product Platform Guide has been approved
as a 34th formal document (adoption pending). All documents share the
AOmation brand layout, A4 portrait, aomation-logo header, and cyan
footer.

**Table — Companion documents:** *Documentation coverage per product
(v3.0 — Operations and Reference planned for Q2 2026)*

| **Product**               | **Master**                  | **Architecture**                  | **Operations**                         | **Reference**                         | **Gap Analysis**           | **Why We Win (pptx)**             |
|---------------------------|-----------------------------|-----------------------------------|----------------------------------------|---------------------------------------|----------------------------|-----------------------------------|
| **Foundation (this doc)** | ✓ foundation-master.docx | ✓ foundation-architecture.docx | Q2 '26 · foundation-operations.docx | Q2 '26 · foundation-reference.docx | —                          | —                                 |
| **WGE**                   | ✓ wge-master.docx        | ✓ wge-architecture.docx        | Q2 '26 · wge-operations.docx        | Q2 '26 · wge-reference.docx        | ✓ wge-gap-analysis.docx | ✓ wge-why-we-win-aomation.pptx |
| **Discovery**             | ✓ dsc-master.docx        | ✓ dsc-architecture.docx        | Q2 '26 · dsc-operations.docx        | Q2 '26 · dsc-reference.docx        | ✓ dsc-gap-analysis.docx | ✓ dsc-why-we-win-aomation.pptx |
| **Protect**               | ✓ pct-master.docx        | ✓ pct-architecture.docx        | Q2 '26 · pct-operations.docx        | Q2 '26 · pct-reference.docx        | ✓ pct-gap-analysis.docx | ✓ pct-why-we-win-aomation.pptx |
| **Migrate**               | ✓ mig-master.docx        | ✓ mig-architecture.docx        | Q2 '26 · mig-operations.docx        | Q2 '26 · mig-reference.docx        | ✓ mig-gap-analysis.docx | ✓ mig-why-we-win-aomation.pptx |
| **Observability**         | ✓ obs-master.docx        | ✓ obs-architecture.docx        | Q2 '26 · obs-operations.docx        | Q2 '26 · obs-reference.docx        | ✓ obs-gap-analysis.docx | ✓ obs-why-we-win-aomation.pptx |
| **MFT**                   | ✓ mft-master.docx        | ✓ mft-architecture.docx        | Q2 '26 · mft-operations.docx        | Q2 '26 · mft-reference.docx        | ✓ mft-gap-analysis.docx | ✓ mft-why-we-win-aomation.pptx |

**Platform Guide:** A cross-product introduction (AO Platform —
Platform Guide) has been approved as a 34th formal document. It will
serve as the entry point for prospects evaluating the full platform
before picking which of the seven bundles they require. Publication
scheduled alongside the Q2 2026 Operations and Reference rollout.

---

## Annex A — Doc Structure Proposal (formerly doc-structure-proposal.md)

**AO Platform — Documentation Structure Proposal**

*Five-family per-product documentation model (v3.0)*

*Master · Architecture · Operations · Reference · Gap Analysis*

**Adds Operations Guide and Reference Manual to the existing
three-family model. Defines non-overlapping scope per family,
authorship, cadence, and transition plan.**

AOmation GmbH, Köln — April 2026

**Proposal version 1.0**

Published: April 21, 2026

For adoption decision

Next scheduled review: after adoption

*This proposal supersedes the v2.0 three-family documentation model. It
adds two new document families (Operations Guide and Reference Manual),
reassigns content scope to prevent overlap, establishes a transition
plan with phased delivery, and enumerates open questions requiring
executive sign-off.*

<table>
<colgroup>
<col style="width: 100%" />
</colgroup>
<tbody>
<tr class="odd">
<td><p><strong>Decision Required</strong></p>
<p>This proposal requires adoption by the AOmation engineering and product leadership before the new document families enter production. Review the Scope Matrix in Chapter 3 carefully — it is the core contract that prevents overlap between families. Open Questions in Chapter 11 require explicit answers before Phase 2 begins.</p></td>
</tr>
</tbody>
</table>

**Table of Contents**

**Table of Tables**

**Table of Figures**

**1. Background**

The current (v2.0) structure delivers three consolidated documents per
product — Master, Architecture, and Gap Analysis — plus a supplementary
sales-enablement deck (Why We Win pptx). This has worked well for the
initial launch but has accumulated two structural gaps.

**1.1 Operational know-how is scattered**

Install guides, upgrade procedures, backup/restore runbooks,
troubleshooting paths, and day-2 operations live fragmented inside the
Master document where they compete for attention with strategic and
design rationale. Operators end up searching a 150 KB document for a
500-word runbook.

**1.2 There is no dense reference document**

Every API endpoint, every CLI command, every configuration key, every
error code currently requires the reader to either dig through the
Master or drop into raw Rustdoc output. Operators doing a lookup want a
single, alphabetised, "look it up" reference.

**1.3 Comparable platforms have already solved this**

BMC Control-M, Apache Airflow, HashiCorp Vault, and Elastic Stack all
publish operational runbooks and reference material as separate document
families rather than embedding them in strategy or design documents. The
AOmation documentation family should adopt the same pattern.

**2. Design Principles**

Each document family must answer a single, distinct reader question. If
two families overlap, we merge them. The five questions this structure
answers are:

**Table 2.1:** *Reader-question map — one question per document family*

| **#** | **Document family**        | **Answers the question**                                   | **Reader**                       | **Typical length** |
|-------|----------------------------|------------------------------------------------------------|----------------------------------|--------------------|
| **1** | Master                     | "What is this product, comprehensively?"                   | Architect, tech buyer            | 50–170 KB          |
| **2** | Architecture               | "What is it made of, and how does it deploy?"              | Infrastructure architect         | 40–60 KB           |
| **3** | Operations Guide (new)     | "How do I install, upgrade, and run it in production?"     | Operator, SRE, DBA               | 60–120 KB          |
| **4** | Reference Manual (new)     | "What are the exact APIs, CLIs, configs, and errors?"      | Developer, operator doing lookup | 80–200 KB          |
| **5** | Gap Analysis               | "How does it compare to incumbents, and how do I migrate?" | Procurement, migration lead      | 50–90 KB           |
| **—** | Why We Win (supplementary) | "Why should we pick AOmation?"                             | Sales enablement                 | 1–2 MB pptx        |

Supplementary materials — pptx decks, datasheets, case studies — are not
part of the core family. They are marketing deliverables that reference
the five core documents rather than replacing any of them.

<img src="media/0c19a53c574e887af00cb2b7521dd6a3744627ae.png" style="width:6.45833in;height:3.875in" />

**Figure 2.1:** *Five-family per-product documentation structure*

**3. Scope Matrix — What Goes Where**

To prevent overlap, each family has a strict content rule. If a piece of
content fits in more than one family, it belongs to the family lower in
this chapter's numbering (i.e., reference and operations pull content
out of master, not the other way around).

**3.1 Master document**

Covers: strategic context, design rationale, product overview,
consolidated design notes.

-   Product vision and positioning statement.

-   Abstract and product overview (executive-summary level).

-   Consolidated design documents (every authored design note for the
    product).

-   Architectural decisions captured as ADRs (embedded, not linked).

-   Licensing overview — OSS base + ACL commercial tier, same figure in
    every master.

-   Companion-document family cross-reference.

Does NOT contain: step-by-step operational procedures, CLI syntax
tables, error code catalogues, performance-tuning cookbooks, migration
playbooks. Those belong in Operations or Reference.

**3.2 Architecture document**

Covers: what the product is made of at the Rust crate level, how it
deploys, and compatibility.

-   Package statistics — crate count, LOC, test count, status.

-   Crate catalogue organised by functional category with per-crate
    descriptions.

-   Architectural principles — brand, toolchain, compliance posture.

-   Deployment model — bundle layout, embedded vs service mode.

-   Supported platforms and compatibility matrix.

-   Governance — licensing, support tiers, change management.

Does NOT contain: tutorials, runbooks, CLI reference pages, error
messages, or strategic positioning.

**3.3 Operations Guide (new family)**

Covers: running the product in production, from day 1 to day N.

**Table 3.1:** *Operations Guide — standard chapter set*

| **Chapter**              | **Content**                                                                                                        |
|--------------------------|--------------------------------------------------------------------------------------------------------------------|
| **Install**              | Prerequisites, supported OS/kernel versions, installer steps, first-boot verification, offline install procedures. |
| **Upgrade**              | Version-to-version procedures, rollback, compatibility matrix, data migration.                                     |
| **Backup and Restore**   | Protecting the product's own state, restoring after failure.                                                       |
| **Monitoring**           | Key metrics to watch, alerting thresholds, integration with obs.                                                |
| **Capacity Planning**    | Sizing guidance, scaling rules, resource limits.                                                                   |
| **Troubleshooting**      | Symptom-driven diagnosis tree, common failure modes, log locations.                                                |
| **Disaster Recovery**    | DR runbooks, RPO/RTO commitments, multi-site failover.                                                             |
| **Security Hardening**   | CIS-style checklist, TLS config, RBAC rollout, audit logging.                                                      |
| **Operational Runbooks** | Step-by-step procedures for routine tasks — add user, rotate key, apply patch.                                     |
| **Performance Tuning**   | Where the knobs are, how to turn them, when to call support.                                                       |

Does NOT contain: design rationale, crate listings, competitive
positioning.

**3.4 Reference Manual (new family)**

Covers: every API, CLI command, configuration key, event, and error the
product exposes.

**Table 3.2:** *Reference Manual — standard chapter set*

| **Chapter**                 | **Content**                                                               |
|-----------------------------|---------------------------------------------------------------------------|
| **CLI Reference**           | Every aoctl subcommand, every flag, exit codes, examples.                 |
| **REST API Reference**      | Every endpoint, verbs, request/response schemas, authentication.          |
| **Configuration Reference** | Every config key, default, valid values, environment-variable equivalent. |
| **Event Catalogue**         | Every event type the product emits, schema, routing.                      |
| **Metric Catalogue**        | Every Prometheus/DogStatsD metric, labels, meaning.                       |
| **Error Code Catalogue**    | Every error code, symptom, probable cause, remediation pointer.           |
| **File-Format Reference**   | AO-AIP layout, on-disk schemas, wire formats.                             |
| **SQL Schema Reference**    | Where the product uses its own databases, table definitions.              |
| **Rustdoc Summary**         | The public Rust API surface per crate — autogenerated from cargo doc.     |

Does NOT contain: prose explanations, tutorials, or rationale — strictly
lookup material.

**3.5 Gap Analysis**

Covers: how AO competes and how to migrate off incumbents. Unchanged
from current v2.0 scope.

-   Market context.

-   Competitor profiles — strengths, weaknesses, AO wins.

-   Capability matrix.

-   Migration paths from incumbents with effort estimates.

-   Strategic wins.

**4. Proposed Per-Product Document Family (v3.0)**

After this change, every product ships five formal documents. Foundation
remains the exception — it has no Gap Analysis because it is not sold
separately.

**Table 4.1:** *v3.0 documentation coverage per product*

| **Product**       | **Master** | **Architecture** | **Operations** | **Reference** | **Gap Analysis** | **Why We Win (pptx)** |
|-------------------|------------|------------------|----------------|---------------|------------------|-----------------------|
| **Foundation**    | ✓          | ✓                | ✓              | ✓             | —                | —                     |
| **WGE**           | ✓          | ✓                | ✓              | ✓             | ✓                | ✓                     |
| **Discovery**     | ✓          | ✓                | ✓              | ✓             | ✓                | ✓                     |
| **Protect**       | ✓          | ✓                | ✓              | ✓             | ✓                | ✓                     |
| **Migrate**       | ✓          | ✓                | ✓              | ✓             | ✓                | ✓                     |
| **Observability** | ✓          | ✓                | ✓              | ✓             | ✓                | ✓                     |
| **MFT**           | ✓          | ✓                | ✓              | ✓             | ✓                | ✓                     |

Totals: 33 formal documents (4 Foundation + 5 × 6 other products – 1
missing Foundation-gap). With the 6 pptx decks, the total distributable
artifact count becomes 39 (40 if the proposed Platform Guide in Chapter
11 is adopted).

**5. Naming Convention**

Filenames follow a consistent, machine-parseable pattern:
bundle-family.ext. This enables scripted collection, presentation, and
integrity checks.

**Table 5.1:** *Filename patterns per family*

| **Family**       | **Filename pattern**                   |
|------------------|----------------------------------------|
| **Master**       | ao-\<product>-master.docx              |
| **Architecture** | ao-\<product>-architecture.docx        |
| **Operations**   | ao-\<product>-operations.docx          |
| **Reference**    | ao-\<product>-reference.docx           |
| **Gap Analysis** | ao-\<product>-gap-analysis.docx        |
| **Why We Win**   | ao-\<product>-why-we-win-aomation.pptx |

**5.1 Example — Discovery product**

-   dsc-master.docx

-   dsc-architecture.docx

-   dsc-operations.docx

-   dsc-reference.docx

-   dsc-gap-analysis.docx

-   dsc-why-we-win-aomation.pptx

**6. Source-Material Flow**

Each family is generated from a distinct source set. This keeps
authoring lanes separate and avoids merge conflicts between teams.

**Table 6.1:** *Source material and primary author per family*

| **Family**       | **Generated from**                                                       | **Primary author**             |
|------------------|--------------------------------------------------------------------------|--------------------------------|
| **Master**       | docs/\*.md (consolidated design notes)                                   | Product architects             |
| **Architecture** | bundle-content.js (crate catalogue) + workspace Cargo.toml manifests     | Engineering leads              |
| **Operations**   | docs/ops/\*.md (new subdirectory) + incident postmortems                 | SRE team, operations lead      |
| **Reference**    | Auto-extracted from CLI --help, OpenAPI, cargo doc, config loader source | Tooling (with editorial pass)  |
| **Gap Analysis** | gap-content.js (curated competitive data)                                | Product marketing + architects |
| **Why We Win**   | pptx-content-v2.js (curated positioning)                                 | Product marketing              |

The Operations and Reference families each get their own source
subdirectory so that their contributors can work independently of
Master-document authors.

**7. Layout Consistency**

Every document family uses the same AOmation visual layout. What differs
between families is the chapter content, not the shell.

-   A4 portrait, Arial, 1-inch margins.

-   aomation logo top-right (header) with grey bottom border.

-   Cyan footer: aomation GmbH \| Schloßstraße 8f \| 22041 Hamburg \|
    aomation.de.

-   Title page with version, publication metadata, revision note, and a
    coloured callout.

-   Front matter: Table of Contents, Table of Tables, Table of Figures.

-   Numbered chapters (1., 1.1, 1.1.1).

-   Styled tables with navy header row and alternating body rows.

-   Appendix A (Glossary), B (Methodology), C (Sources).

-   Companion document family section at the end.

**8. Table / Figure Sizing Expectations**

Reference is deliberately the most table-heavy family — that is its
whole purpose. Master and Operations carry prose; Architecture sits
between. These sizing bands set expectations for writers and reviewers.

**Table 8.1:** *Expected table / figure / page counts per family*

| **Family**           | **Expected tables** | **Expected figures** | **Expected pages** |
|----------------------|---------------------|----------------------|--------------------|
| **Master**           | 2–31                | 2–8                  | 15–90              |
| **Architecture**     | 6–12                | 0–2                  | 20–35              |
| **Operations (new)** | 15–30               | 4–10                 | 40–80              |
| **Reference (new)**  | 30–80               | 1–3                  | 60–150             |
| **Gap Analysis**     | 5–10                | 1–3                  | 25–40              |

**9. Versioning Cadence**

Architecture and Reference become nearly mechanical — they are
autogenerated from the source of truth on every release. Master,
Operations, and Gap Analysis stay authored by humans.

**Table 9.1:** *Revision triggers and cadence per family*

| **Family**       | **Revision trigger**                            | **Cadence**                               |
|------------------|-------------------------------------------------|-------------------------------------------|
| **Master**       | Any major design change                         | Quarterly + ad-hoc                        |
| **Architecture** | Crate added / removed / reclassified            | Every release                             |
| **Operations**   | New runbook, upgrade path, or capacity envelope | Every release + after incident postmortem |
| **Reference**    | Any CLI / API / config change                   | Auto-generated every release              |
| **Gap Analysis** | Competitive landscape shift                     | Quarterly                                 |
| **Why We Win**   | Marketing refresh                               | Quarterly                                 |

**10. Transition Plan**

Phased rollout over four phases spanning April–July 2026. Phase 4 aligns
with the scheduled July 2026 documentation review so the first full v3.0
republication is a release-candidate for that review.

**Table 10.1:** *Four-phase rollout schedule*

| **Phase** | **Timeline** | **Deliverables**                                                                                                                                                                                                                                                     |
|-----------|--------------|----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| **1**     | April 2026   | Adopt five-family structure in docx generator. Update Companion Document Family table in every currently-published doc to show five slots with "planned" markers. Publish revised Masters that move operational content out into "planned Operations Guide" notices. |
| **2**     | May 2026     | Draft first Operations Guide skeleton for every product. Populate Install, Upgrade, Backup/Restore chapters from existing how-to fragments scattered across docs/.                                                                                                   |
| **3**     | June 2026    | Build Reference Manual autogenerator (CLI --help, OpenAPI, cargo doc, config keys). Publish v1.0 of every Reference Manual.                                                                                                                                          |
| **4**     | July 2026    | First full re-publication of all 39 artifacts in the new structure. Retire transitional "this section will move" notices.                                                                                                                                            |

**11. Open Questions Requiring Sign-off**

These questions block full adoption of the v3.0 structure. Each requires
an explicit answer from engineering and product leadership.

**11.1 Foundation Operations and Reference scope**

Question: Do Foundation-specific Operations and Reference docs have
enough content to justify standalone publication?

Context: Foundation is installed once and mostly invisible to operators.
Operators interact with products (WGE, Discovery, Protect, etc.) rather
than with Foundation directly.

Option A (current proposal): Foundation gets its own Operations and
Reference as standalone documents.

Option B: Merge Foundation Operations into WGE Operations and Foundation
Reference into WGE Reference, since WGE always ships alongside
Foundation in practice. Produces 31 formal documents instead of 33.

**11.2 Reference Manual partitioning**

Question: Should Reference ship as a single docx per product, or as
per-surface docxs (CLI reference, API reference, config reference as
separate files)?

A 150 KB single file is easier to search with Ctrl+F. Three 50 KB files
are easier to update and review in pull requests. Tradeoff lands with
the team that owns the autogenerator.

**11.3 ADR location**

Question: Where do Architectural Decision Records live — embedded in
Master, or as their own per-product file?

Current answer: embedded in Master. Alternative: their own per-product
ao-\<product>-adrs.docx. Recommendation: keep embedded unless ADR count
grows beyond approximately 15 per product, at which point the volume
justifies a separate document.

**11.4 Translation policy**

Question: Which documents get German translations?

Proposal: English is canonical for all five families. German
translations for Gap Analysis and Why We Win to serve the DE market.
Master, Architecture, Operations, and Reference remain English-only
because they are consumed by globally distributed technical teams.

**11.5 Platform Guide (cross-product overview)**

Question: Do we need a cross-product Platform Guide — an "AO Platform
— Platform Guide" that introduces the seven bundles, licensing model,
and compliance posture at a platform level?

Proposal: yes, as a 40–60 KB overview. This becomes a 34th formal
document. It is the first thing a prospect should read before picking
which of the seven bundles they want to evaluate.

**Appendix A — Document Family Comparison**

How the AOmation five-family model compares to three representative
platforms researched during the preparation of this proposal.

**Table A.1:** *Documentation model comparison — AOmation vs incumbents*

| **Source**                         | **Structure**                              | **Per-product documents**                                              |
|------------------------------------|--------------------------------------------|------------------------------------------------------------------------|
| **AOmation AO Platform (v3.0)** | Five curated docx per product + pptx       | 5 (Master, Architecture, Operations, Reference, Gap Analysis) + 1 pptx |
| **BMC Control-M**                  | HTML KB, sections per functional pillar    | 50–100+ guides per version; hundreds across versions + plugins         |
| **Apache Airflow**                 | Multi-package versioned docs               | 15–25 core guides + \~90 provider guide sets                           |
| **HashiCorp Vault**                | Concept / Tutorial / Ops / API / CLI split | 5 canonical families published per product                             |

**Appendix B — Acronyms**

| **Acronym** | **Expansion**                                        |
|-------------|------------------------------------------------------|
| **ACL**     | AOmation Commercial License.                         |
| **ADR**     | Architectural Decision Record.                       |
| **API**     | Application Programming Interface.                   |
| **CLI**     | Command-Line Interface.                              |
| **DBA**     | Database Administrator.                              |
| **DR**      | Disaster Recovery.                                   |
| **OpenAPI** | OpenAPI Specification (REST API description format). |
| **RBAC**    | Role-Based Access Control.                           |
| **RPO**     | Recovery Point Objective.                            |
| **RTO**     | Recovery Time Objective.                             |
| **SLA**     | Service Level Agreement.                             |
| **SRE**     | Site Reliability Engineer.                           |
| **TLS**     | Transport Layer Security.                            |

**Appendix C — Decision Log**

To be populated after the proposal review meeting. Each open question
from Chapter 11 receives a recorded decision, decider, date, and
rationale.

---

## Persistence

foundation is the substrate that other packages' persistence
layers build on. It exposes the **`foundation/kv`** family
(redb embedded + TiKV distributed) plus the cross-cutting
[`base-persistence.md`](base-persistence.md) reference
that catalogues every backend used across the workspace.

**foundation's own persistent state is minimal:**

| Resource | Backend | Notes |
|---|---|---|
| Profile config (`~/.config/aomation/profiles.yaml`) | YAML file | Per-user config, never platform state. SecretRef indirections — no secrets stored in the file. |
| Plugin discovery cache (resolved `aoctl-*` paths) | n/a | Computed per invocation; not cached. |
| KV store data — used BY other packages, not foundation itself | redb / TiKV | See `foundation/kv/{embedded,tikv}` |

**`foundation/kv` — the substrate other packages consume:**

| Mode | Backend | Used by (today) |
|---|---|---|
| `local` | `kv-embedded` (redb) | `obs` manifest catalog, `mft` partner / token state, `pct` chain index where applicable |
| `in_memory` | RwLock-backed in-memory KV | tests, ephemeral runs |
| `distributed` | `kv-tikv` single-node | future per-product distributed KV |
| `clustered` | `kv-tikv` cluster | future per-product clustered KV |

**The pluggability story:**

Every product / utility that needs a KV imports `foundation/kv`
and uses the `KvStore` trait. Operators flip the underlying
implementation via the unified `[persistence]` config block; the
products don't care which backend they got. This is the
foundational guarantee that makes the platform's "configurable
persistence layer" promise hold across products.

**Sovereignty:** redb (embedded) is fully sovereign — Rust-native
crate, zero network dependencies. TiKV (distributed) is Apache
2.0 self-hostable. Profile config is per-user YAML on the
operator's host.

For backend-by-backend trade-offs, see
[`base-persistence.md`](base-persistence.md).
