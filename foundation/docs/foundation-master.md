**AO Platform — Foundation — Master Reference**

*Shared Substrate & Core Platform Services — used by every AO product (dsc / mft / mig / obs / pct {bkp, rst, rcv, arc} / wge)*

*Common substrate — asset graph, AIP container, KV abstraction, API server, crypto, RBAC, transport, CLI dispatcher, persistence layer*

**2 source documents consolidated · 4 tables · 524 source lines · 2,419
words**

AOmation GmbH, Köln — April 2026

**Document version 2.0**

Published: April 21, 2026

Content cutoff: April 21, 2026

Next scheduled review: July 2026

*This revision (v2.0): rebuilt in the AOmation architecture-document
layout. Extracts markdown tables from source design documents and
renders them as styled tables with captions. Retains full title page,
Table of Contents, Table of Tables, Table of Figures, and Appendix
A/B/C, companion document family section — matching the sibling
Architecture and Gap Analysis documents.*

<table>
<colgroup>
<col style="width: 100%" />
</colgroup>
<tbody>
<tr class="odd">
<td><p><strong>Source Attribution</strong></p>
<p>Each chapter in this master document is sourced from a canonical design document in docs/ of the AO Platform Rust workspace. Source filenames are cited at the start of each chapter. Tables are extracted verbatim from the source markdown and rendered in the AOmation brand style. For the authoritative raw text, consult the named source file in the workspace.</p></td>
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

This master document is the comprehensive reference for the Foundation
bundle. It combines 2 source documents into a single structured
reference with consistent layout, preserving the content fidelity of
each source while applying uniform AOmation brand styling, table
formatting, and navigation aids.

**1.2 Companion Documents**

This master document is one of three documents published per product:

-   Architecture document — crate inventory, per-crate descriptions,
    deployment model. Light-weight reference (40–80 KB).

-   Gap Analysis document — competitive positioning, capability matrix,
    migration paths from incumbents. Available for all products except
    Foundation.

-   Master document (this document) — full consolidated design and
    implementation reference. Deepest of the three.

**1.3 Source Documents**

The following canonical source documents are consolidated in this
master:

**Table 1.1:** *Source documents consolidated in this master*

| **Source File**               | **Chapter Title**                 | **Tables** | **Lines** |
|-------------------------------|-----------------------------------|------------|-----------|
| **ao-platform-cli-design.md** | Platform CLI Design Specification | 1          | 472       |
| **phase-split-plan.md**       | Phase Split and Delivery Plan     | 3          | 52        |

**2. Document Statistics**

High-level statistics for this master document:

**Table 2.1:** *Foundation master document — statistics*

| **Metric**                               | **Value**                                                    |
|------------------------------------------|--------------------------------------------------------------|
| **Source documents consolidated**        | 2                                                            |
| **Total tables (extracted from source)** | 4                                                            |
| **Source markdown lines**                | 524                                                          |
| **Source markdown words**                | 2,419                                                        |
| **Document version**                     | 2.0                                                          |
| **Layout**                               | AOmation architecture-document standard                      |
| **Brand**                                | Primary blue #0A3D6B, secondary #2E75B6, cyan accent #00B0F0 |

**3. Platform CLI Design Specification**

Source: ao-platform-cli-design.md

**AO Platform — CLI Design Specification**

This document specifies the kubectl/docker-style CLI surface for the six
AO Platform applications:

-   ao-ai-document — document classification and metadata generation

-   ao-ai-discover — orchestrator above the discover engine crates

-   ao-ai-programme — multi-project management (renamed from
    ao-ai-project)

-   orc-protect — backup and disaster recovery planning

-   ao-ai-migrate — data and workload migration

-   orc-recovery — standalone disaster recovery execution

**3.1 Conventions**

All six CLIs follow the kubectl/docker convention codified in
ao-cli-common:

-   Noun-first nested subcommands at every level: ao-ai-discover
    filesystem list, orc-protect plan recreate --filesystem \<id>

-   --help works at every level — top, noun, verb, sub-sub-command

-   Examples in after_help for every leaf subcommand

-   Global flags inherited from ao-cli-common::GlobalArgs: - -e,
    --elapsed — print wall-clock elapsed time to stderr - -v, --verbose
    (repeatable) - -q, --quiet - -c, --config \<path> — override default
    config file - -o, --output \<fmt> — text/json/yaml/wide

The three-layer model is exposed in every CLI that touches filesystems.
The layer is the noun: filesystem (layer 1), content (layer 2), mount
(layer 3). Once you learn ao-ai-discover filesystem list, you also know
orc-protect filesystem describe \<id> and ao-ai-migrate filesystem map
\<src> \<dst>.

**3.2 ao-ai-document**

Document classifier. Consumes File assets from the asset graph, applies
classification rules, writes DataMeta records with DataClassification
tags.

\[code block\]

ao-ai-document

├── classify

│ ├── run Run classification against files matching a query

│ ├── plan Show what would be classified, don't modify

│ └── verify Re-classify and report disagreements

├── rule

│ ├── list List loaded classification rules

│ ├── add Add a rule from file or stdin

│ ├── remove Remove a rule by id

│ └── test Test a rule against a sample file

├── stats

│ └── show Show counts: by-classification, by-fs, by-host

└── export

├── csv Export classified files as CSV

└── json Export as JSON

**3.2.1 Example: classify run**

\[code block\]

USAGE: ao-ai-document classify run \[OPTIONS\]

OPTIONS:

--filesystem \<id> Limit to files contained in this filesystem

--host \<host> Limit to files on this host

--since \<time> Only files modified since this time

--rules \<path> Override rule set

--concurrency \<n> Parallel workers (default 8)

--dry-run Don't write classification updates back

EXAMPLES:

$ ao-ai-document classify run --filesystem fs-abc123

$ ao-ai-document classify run --host db-01 --since 2026-04-01T00:00:00Z

$ ao-ai-document classify run --dry-run

**3.3 ao-ai-discover**

Top-level discover orchestrator. Sits above the per-engine crates and
exposes the three-layer filesystem model through explicit
filesystem/content/mount nouns.

\[code block\]

ao-ai-discover

├── filesystem (layer 1: filesystem-self)

│ ├── list List known filesystems by family

│ ├── get Show details for one filesystem

│ ├── describe Detailed view including recreation command

│ ├── extract Run a layer-1 extraction against a target

│ └── recreate-spec Print the shell command to recreate this fs

├── content (layer 2: content)

│ ├── walk Run a content walk against a target

│ ├── stats Aggregate stats for content in a filesystem

│ └── search Find files matching a query

├── mount (layer 3: mount records)

│ ├── list List mounts on a host

│ ├── get Show one mount record

│ ├── extract Re-extract mounts from a host

│ └── tree Show mount dependency tree

├── network (network discovery: L2/L3/SNMP)

├── storage (storage array discovery)

├── fabric (HPC/IB/FC discovery)

├── cloud (cloud compute discovery)

└── run

├── full Run every enabled engine against a target list

├── plan Show what would run

└── status Status of in-flight or recent runs

**3.3.1 Example: filesystem list**

\[code block\]

USAGE: ao-ai-discover filesystem list \[OPTIONS\]

OPTIONS:

--family \<family> local \| cluster \| network \| object

--host \<host> Filter by host

--fs-type \<type> Filter by filesystem type

-o, --output \<fmt> text \| json \| yaml \| wide

EXAMPLES:

$ ao-ai-discover filesystem list

$ ao-ai-discover filesystem list --family cluster

$ ao-ai-discover filesystem list --family local --fs-type ext4

$ ao-ai-discover filesystem list --family local -o wide

**3.3.2 Example: filesystem extract**

\[code block\]

USAGE: ao-ai-discover filesystem extract \[OPTIONS\] \<TARGET>

EXAMPLES:

$ ao-ai-discover filesystem extract /dev/sda1

$ ao-ai-discover filesystem extract /mnt/data

$ ao-ai-discover filesystem extract s3://eu-central-1/company-data

$ ao-ai-discover filesystem extract nfs://nfs-srv01/srv/data

**3.3.3 Example: mount list**

\[code block\]

USAGE: ao-ai-discover mount list \[OPTIONS\]

OPTIONS:

--host \<host> Limit to mounts on this host

--persistence \<kind> boot \| runtime \| ondemand \| bind

--fs-type \<type> Filter by filesystem type

--fs-family \<family> local \| cluster \| network \| object

EXAMPLES:

$ ao-ai-discover mount list --host db-01 --persistence boot

$ ao-ai-discover mount list --fs-type cifs

$ ao-ai-discover mount list --fs-family network

**3.4 ao-ai-programme**

Multi-project management. A programme is a collection of related
projects (asset catalogues, governance scope); a project is an
individual execution unit with its own resources, timeline, and critical
path.

\[code block\]

ao-ai-programme

├── programme

│ ├── list List programmes

│ ├── create Create a new programme

│ ├── show Show programme details

│ ├── delete Delete a programme

│ └── projects List projects in a programme

├── project

│ ├── list List projects (filterable by programme)

│ ├── create Create a new project

│ ├── show Show project details

│ ├── update Update project metadata

│ ├── delete Delete a project

│ ├── start Mark a project as active

│ ├── pause Pause an active project

│ ├── complete Mark a project as complete

│ └── status Show project execution status

├── asset-catalogue

│ ├── attach Attach an asset catalogue to a programme

│ ├── detach Detach

│ └── list List catalogues attached to a programme

├── governance

│ ├── policy Manage governance policies

│ └── audit Show audit log

└── critical-path

└── show Show the critical path for a project's execution graph

**3.4.1 Example: programme create**

\[code block\]

USAGE: ao-ai-programme programme create \[OPTIONS\] \<NAME>

OPTIONS:

--description \<text>

--owner \<user>

--start-date \<date>

--end-date \<date>

--tag \<tag> Repeatable

EXAMPLE:

$ ao-ai-programme programme create "Q3-DC-Migration" \\

--owner alice@example.com \\

--start-date 2026-05-01 \\

--end-date 2026-09-30

**3.5 orc-protect**

Backup and disaster recovery planning. Consumes the three-layer asset
graph to produce restore plans for each of the four scenarios
(content-only, recreate-then-restore, mount-and-restore, cross-family).

\[code block\]

orc-protect

├── plan

│ ├── content Generate a content-only restore plan

│ ├── recreate Generate a recreate-then-restore plan

│ ├── remount Generate a mount-and-restore plan

│ ├── migrate Generate a cross-family migration plan

│ └── validate Validate a plan against the current asset state

├── policy

│ ├── list List protection policies

│ ├── create Create a policy

│ ├── apply Apply a policy to a filesystem or host

│ └── audit Show policy compliance status

├── snapshot

│ ├── create Trigger a snapshot via the underlying fs

│ ├── list List snapshots for a filesystem

│ ├── delete Delete a snapshot

│ └── restore Restore from a snapshot

├── target

│ ├── list List backup targets

│ ├── add Add a new target

│ └── verify Verify target reachability

└── status

└── show Show protection status

**3.5.1 Example: plan recreate (the canonical three-layer use case)**

\[code block\]

USAGE: orc-protect plan recreate --filesystem \<ID> \[OPTIONS\]

OPTIONS:

--filesystem \<id> Source filesystem

--target-device \<dev> Block device on the target host

--target-host \<host> Target host

--restore-from \<src> Backup target to restore content from

-o, --output \<fmt> text \| yaml \| json — yaml is the executable plan
format

EXAMPLE:

$ orc-protect plan recreate \\

--filesystem fs-abc123 \\

--target-device /dev/sda1 \\

--target-host new-db-01 \\

--restore-from backup-target-prod \\

-o yaml \> plan.yaml

The output plan has three sections, one per layer:

\[code block\]

plan_kind: recreate_then_restore

filesystem_id: fs-abc123

target:

host: new-db-01

device: /dev/sda1

steps:

\- layer: filesystem-self

action: recreate

command: mkfs.ext4 -U 8a7d3b6c... -L data-vol -b 4096 -I 256 /dev/sda1

\- layer: mount

action: register

fstab_entry: \|

UUID=8a7d3b6c... /var/lib/postgresql/15/main ext4
rw,noatime,nodiratime,data=ordered 0 2

\- layer: mount

action: mount

mount_point: /var/lib/postgresql/15/main

\- layer: content

action: restore

source: backup-target-prod://snapshots/fs-abc123/2026-04-07T03:00:00Z

destination: /var/lib/postgresql/15/main

method: rsync --archive --acls --xattrs --hard-links --sparse

This is the load-bearing example of why the three-layer model matters:
the plan can only be generated correctly when all three layers are
queryable separately in the asset graph.

**3.6 ao-ai-migrate**

Data and workload migration. Like orc-protect plan but for moving rather
than restoring.

\[code block\]

ao-ai-migrate

├── plan

│ ├── homogeneous Migrate within the same family (ext4→ext4 on new disk)

│ ├── heterogeneous Migrate across families (S3→CephFS, NFS→GPFS)

│ ├── lift-and-shift Migrate VM/workload + its filesystems together

│ └── validate Validate a migration plan

├── workflow

│ ├── assess Assess source readiness

│ ├── ddl Generate target schema (database migrations)

│ ├── data Run the data copy phase

│ ├── validate Verify target equivalence after data copy

│ └── cutover Switch traffic from source to target

├── source

│ ├── list List discovered sources

│ └── analyse Run an assessment against a source

├── target

│ ├── list List configured targets

│ ├── provision Provision a new target

│ └── teardown Tear down a target after rollback

└── status

└── show Migration job status

**3.6.1 Example: plan heterogeneous**

\[code block\]

USAGE: ao-ai-migrate plan heterogeneous --source \<ID> --target \<ID>
\[OPTIONS\]

OPTIONS:

--source \<id> Source filesystem id

--target \<id> Target filesystem id (must already exist)

--map-encryption \<yes\|no> Map source encryption to target

--map-permissions \<yes\|no> Best-effort permission mapping

--tag-mode \<mode> xattr \| object-tags \| none

--copy-method \<method> rsync \| rclone \| s3-sync \| custom-script

EXAMPLE: S3 to CephFS migration

$ ao-ai-migrate plan heterogeneous \\

--source fs-s3-company-data \\

--target fs-cephfs-company-data \\

--map-encryption yes \\

--tag-mode xattr

The migration plan contains: source-layer-1 read, target-layer-1 prep
verification, content copy, post-copy verification, cleanup phase.

**3.7 orc-recovery**

Standalone disaster recovery execution. Consumes plans produced by
orc-protect plan and executes them step-by-step. Designed to run in
air-gapped DR sites where the rest of the AO platform isn't necessarily
available.

\[code block\]

orc-recovery

├── plan

│ ├── load Load a plan from yaml/json file

│ ├── show Show the loaded plan

│ ├── validate Validate the plan against the current host

│ └── estimate Estimate execution time and resource needs

├── execute

│ ├── all Execute the entire plan

│ ├── step Execute one named step

│ ├── from Execute from a specific step onwards

│ └── until Execute up to (but not including) a specific step

├── verify

│ ├── filesystem Verify the recreated fs matches the source spec

│ ├── content Verify content integrity post-restore

│ └── mount Verify mount points are active

├── rollback

│ ├── prepare Prepare a rollback point

│ ├── execute Execute a rollback

│ └── list List available rollback points

├── status

│ ├── show Show current execution status

│ └── log Show execution log

└── system

├── list List the 55 known DR systems

├── describe Show details for one DR system

└── health Health check the local system

**3.7.1 Example: execute all**

\[code block\]

USAGE: orc-recovery execute all \[OPTIONS\] \<PLAN_FILE>

OPTIONS:

--confirm Require interactive confirmation per step

--dry-run Show what each step would do, don't run

--skip-validation Skip pre-execution validation

--resume-from \<step> Resume from a specific step (after a previous
failure)

--log-file \<path> Write detailed log to a file

EXAMPLES:

$ orc-recovery execute all plan.yaml

$ orc-recovery execute all plan.yaml --dry-run

$ orc-recovery execute all plan.yaml --resume-from restore-content

**3.8 Cross-CLI patterns**

**3.8.1 Output format consistency**

All six CLIs accept -o text (default), -o json, -o yaml, and -o wide.
Wide includes more columns than the default.

**3.8.2 Error exit codes**

**Table 3.1:** *Data table (2 columns)*

| **Code** | **Meaning**                   |
|----------|-------------------------------|
| **0**    | Success                       |
| **1**    | General error                 |
| **2**    | Invalid usage / bad arguments |
| **3**    | Resource not found            |
| **4**    | Permission denied             |
| **5**    | Backend unavailable           |
| **6**    | Plan validation failed        |
| **7**    | Step execution failed         |
| **8**    | Verification failed           |

**3.8.3 Confirmation prompts**

Destructive operations (delete, cutover, rollback execute) default to
requiring --yes to skip the interactive prompt.

**3.8.4 Streaming output**

For long-running operations (content walk, protect plan validate,
recovery execute all), all six CLIs stream progress to stderr while
keeping stdout reserved for the final structured result.

**3.8.5 Configuration file location**

All six CLIs read \~/.ao/config.yaml by default. Override with --config
\<path> or the AO_CONFIG environment variable.

**3.9 Implementation notes**

These CLIs do not yet exist in the ao workspace — they live in separate
repositories that this design document is meant to guide. Each CLI is a
binary in its own repo, but they all depend on:

-   ao-cli-common — for GlobalArgs, Timer, examples!{},
    KUBECTLHELPTEMPLATE

-   asset — for the asset graph types

-   discover-fs-core — for the three-layer extractor traits

-   discover-fs-mounts-linux, discover-fs-local-linux and the
    per-family extractor crates — for actual extraction work

When the CLIs are built (multi-session work, scheduled per the
discover-engines roadmap), they should follow this specification exactly
so that the platform feels like one coherent product family rather than
six independent tools.

The skeleton CLIs in the existing workspace
(discover-network/-storage/-fabric/-cloud from prior sessions)
already follow the kubectl convention. They serve as the working pattern
for how each AO platform CLI's subcommand tree should be structured.

**4. Phase Split and Delivery Plan**

Source: phase-split-plan.md

**AO Platform — Product Split Plan**

**4.1 Five products + shared foundation**

**Table 4.1:** *Data table (4 columns)*

| **Product**    | **Directory**      | **Crates** | **Competes with**                              |
|----------------|--------------------|------------|------------------------------------------------|
| **foundation** | crates/foundation/ | 30         | (shared infrastructure)                        |
| **dsc**        | crates/dsc/        | 106        | BMC Helix Discovery, ServiceNow ITOM, Device42 |
| **pct**        | crates/pct/        | 31         | Veeam, Rubrik, Cohesity, Commvault, Veritas    |
| **obs**        | crates/obs/        | 20         | Datadog, Dynatrace, BMC Helix Ops, Grafana     |
| **mft**        | crates/mft/        | 24         | IBM Sterling, Axway CFT, GoAnywhere, MOVEit    |
| **mig**        | crates/mig/        | 9          | Stibo, Talend Migration, Carbonite Migrate     |
| **wge**        | crates/wge/        | 37         | Airflow, Argo, Temporal, Camunda (BPMN)        |

**4.2 Dependency graph**

\[code block\]

foundation (30)

↗ ↑ ↑ ↖ ↑ ↑

dsc(106) pct(31) obs(20) mft(24) mig(9) wge(37)

No cross-product dependencies.

**4.3 Foundation crates**

**Table 4.2:** *Data table (2 columns)*

| **Crate**                    | **Purpose**                                           |
|------------------------------|-------------------------------------------------------|
| **asset**                 | Asset taxonomy, identity, relationships, store        |
| **ao-cli-common**            | CLI plumbing                                          |
| **ao-http-runner**           | HTTP transport trait + auth composition               |
| **ao-http-runner-reqwest**   | Production runner (retry, breaker, TLS-pin)           |
| **ao-observability**         | Event sink abstraction                                |
| **ao-observability-metrics** | Metrics SDK + Prometheus exporter                     |
| **ao-aoctl**                 | Top-level CLI dispatcher                              |
| **ao-api-server**            | Axum REST API framework                               |
| **ao-crypto**                | AES-256-GCM + ChaCha20-Poly1305 + envelope encryption |
| **ao-compress**              | zstd/lz4/gzip compression                             |

**4.4 MCP servers (future)**

**Table 4.3:** *Data table (3 columns)*

| **Server**     | **Product** | **Responsibility**                                 |
|----------------|-------------|----------------------------------------------------|
| **dsc-mcp** | dsc         | Asset graph queries, CMDB push                     |
| **pct-mcp** | pct         | Job management, policy CRUD, restore triggers      |
| **obs-mcp** | obs         | Metrics queries, alert management                  |
| **mft-mcp** | mft         | Transfer status, partner management, audit queries |

**4.5 Split execution**

The directory structure IS the split. No crate moves needed. Foundation
becomes a published dependency (private registry). Each product gets its
own workspace, Cargo.lock, CI pipeline.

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

This master document is the comprehensive reference for the named bundle
of the AO Platform. Unlike the accompanying Architecture document
(which is a crate-level inventory) and Gap Analysis document (which is
competitive positioning), this master document consolidates all design
notes, implementation plans, user-facing guides, and operational
references for the bundle into a single source.

It is intended for architects, engineering leads, operators, and
technical writers who need depth beyond the architecture summary —
including design rationale, protocol details, and operational
procedures.

**Research and Data Sources**

The chapter content is drawn directly from the canonical per-product
design documents maintained in docs/ of the AO Platform Rust
workspace. Each source document is attributed at the start of its
chapter.

Tables are extracted from the source markdown and rendered with the
AOmation brand styling. Source-file provenance is preserved so readers
can trace any content back to its authoring document.

**Assumptions and Limitations**

All Rust toolchain references are to Rust 1.94.1 (the canonical
workspace toolchain). No earlier toolchain variants exist in the
codebase.

Compliance claims (BSI C5 Type 2, DSGVO, ISO 27001/27701/42001, EU AI
Act, NIS-2, eIDAS 2.0) refer to the AO Platform as deployed by
AOmation GmbH at its Köln, Germany headquarters. Customer self-hosted
deployments must be separately certified.

Implementation status in this document reflects the state of the
workspace at the content cutoff date. Sections marked as skeleton,
design, or pending describe intent; consult the current Cargo workspace
for authoritative implementation status.

**Update Cadence**

Master documents are republished whenever any of their component source
documents changes materially. Expect a refresh at each quarterly
platform release and on an ad-hoc basis between releases.

The next scheduled review is July 2026.

**Appendix C — Sources and References**

The analysis in this document draws on the following classes of sources.

**Primary Technical Sources**

-   AO Platform Rust workspace (canonical bundle: ao_ai.7z).

-   Per-product design documents in docs/ (see chapter source
    attributions).

-   Per-crate README.md files and module-level rustdoc comments.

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
catalogue, package statistics, deployment model), and a Gap Analysis
(competitive positioning, capability matrix, migration paths from
incumbents) for products with a customer-facing competitive narrative.
A supplementary "Why We Win" companion accompanies each product for
sales enablement. All documents share the AOmation brand layout, A4
portrait, aomation-logo header, and cyan footer.

**Doc-tier template (active as of 2026-05-08).** Each package carries
2-, 3-, or 4-doc set per its market positioning:

- **Tier A — 4-doc (products with customers):** master / architecture /
  gap-analysis / why-we-win — `dsc`, `mft`, `mig`, `obs`, `pct`, `wge`.
- **Tier B — 3-doc (utilities with competitive position):** master /
  architecture / gap-analysis — `aip`, `etr`, `snap`. No why-we-win
  (`snap-why-we-win.md` was folded into `snap-master.md` Annex A on
  2026-05-13).
- **Tier C — 2-doc (plain utilities, internal substrate):** master /
  architecture — `emit`, `exec`, `foundation`, `objstore`, `orc`.

`base-persistence.md` is a documented Tier C exception — it is
a cross-cutting reference cited by `<product>-architecture.md` files
and `aip-gap-analysis.md`, retained as a third doc.

**Table — Companion documents:** *Documentation coverage per package
(active doc-tier template).*

| **Package**       | **Tier** | **Master** | **Architecture** | **Gap Analysis** | **Why We Win** |
|-------------------|----------|------------|------------------|------------------|----------------|
| **foundation** *(this doc)* | C | ✓ | ✓ | — | — |
| **emit** | C | ✓ | ✓ | — | — |
| **exec** | C | ✓ | ✓ | — | — |
| **objstore** | C | (pending) | (pending) | — | — |
| **orc** | C | ✓ | ✓ | — | — |
| **aip** | B | ✓ | ✓ | ✓ | — |
| **etr** | B | ✓ | ✓ | ✓ | — |
| **snap** | B | ✓ (incl. Annex A) | ✓ | ✓ | — |
| **dsc** | A | ✓ | ✓ | ✓ | ✓ |
| **mft** | A | ✓ | ✓ | ✓ | ✓ |
| **mig** | A | ✓ | ✓ | ✓ | ✓ |
| **obs** | A | ✓ | ✓ | ✓ | ✓ |
| **pct** | A | ✓ | ✓ | ✓ | ✓ |
| **wge** | A | ✓ | ✓ | ✓ | ✓ |

---

## Annex A — Platform CLI Design (formerly platform-cli-design.md)

> **Notice (2026-05-13):** This annex preserves the original
> Platform CLI Design as written before the 2026-05-07 `ao-`-prefix
> purge. Product names appear in their pre-purge form
> (`ao-ai-discover`, `ao-ai-migrate`, `ao-aip`, `ao-mft`, `ao-wge`,
> `ao-wgectl`, etc.); read those today as `dsc`, `mig`, `aip`, `mft`,
> `wge`, and `wgectl-cli` (the new top-level operator CLI is
> `aoctl <product>`). The design intent is unchanged.

**AO Platform**

AO Platform — CLI Design Specification

AOmation GmbH

April 2026

**AO Platform — CLI Design Specification**

This document specifies the kubectl/docker-style CLI surface for the

six AO Platform applications:

> • \`ao-ai-document\` — document classification and metadata generation
>
> • \`ao-ai-discover\` — orchestrator above the discover engine crates
>
> • \`ao-ai-programme\` — multi-project management (renamed from
> ao-ai-project)
>
> • \`orc-protect\` — backup and disaster recovery planning
>
> • \`ao-ai-migrate\` — data and workload migration
>
> • \`orc-recovery\` — standalone disaster recovery execution

**Conventions**

All six CLIs follow the kubectl/docker convention codified in
\`ao-cli-common\`:

> • Noun-first nested subcommands at every level: \`ao-ai-discover
> filesystem list\`, \`orc-protect plan recreate --filesystem \<id>\`
>
> • \`--help\` works at every level — top, noun, verb, sub-sub-command
>
> • Examples in \`after_help\` for every leaf subcommand
>
> • Global flags inherited from \`ao-cli-common::GlobalArgs\`:

\- \`-e, --elapsed\` — print wall-clock elapsed time to stderr

\- \`-v, --verbose\` (repeatable)

\- \`-q, --quiet\`

\- \`-c, --config \<path>\` — override default config file

\- \`-o, --output \<fmt>\` — text/json/yaml/wide

**The three-layer model is exposed in every CLI** that touches
filesystems.

The layer is the noun: \`filesystem\` (layer 1), \`content\` (layer 2),

\`mount\` (layer 3). Once you learn \`ao-ai-discover filesystem list\`,
you

also know \`orc-protect filesystem describe \<id>\` and \`ao-ai-migrate

filesystem map \<src> \<dst>\`.

**ao-ai-document**

Document classifier. Consumes File assets from the asset graph, applies

classification rules, writes DataMeta records with DataClassification
tags.

ao-ai-document ├── classify │ ├── run Run classification against files
matching a query │ ├── plan Show what would be classified, don't modify
│ └── verify Re-classify and report disagreements ├── rule │ ├── list
List loaded classification rules │ ├── add Add a rule from file or stdin
│ ├── remove Remove a rule by id │ └── test Test a rule against a sample
file ├── stats │ └── show Show counts: by-classification, by-fs, by-host
└── export ├── csv Export classified files as CSV └── json Export as
JSON

**Example: classify run**

USAGE: ao-ai-document classify run \[OPTIONS\] OPTIONS: --filesystem
\<id> Limit to files contained in this filesystem --host \<host> Limit
to files on this host --since \<time> Only files modified since this
time --rules \<path> Override rule set --concurrency \<n> Parallel
workers (default 8) --dry-run Don't write classification updates back
EXAMPLES: $ ao-ai-document classify run --filesystem fs-abc123 $
ao-ai-document classify run --host db-01 --since 2026-04-01T00:00:00Z $
ao-ai-document classify run --dry-run

**ao-ai-discover**

Top-level discover orchestrator. Sits above the per-engine crates and

exposes the three-layer filesystem model through explicit

filesystem/content/mount nouns.

ao-ai-discover ├── filesystem (layer 1: filesystem-self) │ ├── list List
known filesystems by family │ ├── get Show details for one filesystem │
├── describe Detailed view including recreation command │ ├── extract
Run a layer-1 extraction against a target │ └── recreate-spec Print the
shell command to recreate this fs ├── content (layer 2: content) │ ├──
walk Run a content walk against a target │ ├── stats Aggregate stats for
content in a filesystem │ └── search Find files matching a query ├──
mount (layer 3: mount records) │ ├── list List mounts on a host │ ├──
get Show one mount record │ ├── extract Re-extract mounts from a host │
└── tree Show mount dependency tree ├── network (network discovery:
L2/L3/SNMP) ├── storage (storage array discovery) ├── fabric (HPC/IB/FC
discovery) ├── cloud (cloud compute discovery) └── run ├── full Run
every enabled engine against a target list ├── plan Show what would run
└── status Status of in-flight or recent runs

**Example: filesystem list**

USAGE: ao-ai-discover filesystem list \[OPTIONS\] OPTIONS: --family
\<family> local \| cluster \| network \| object --host \<host> Filter by
host --fs-type \<type> Filter by filesystem type -o, --output \<fmt>
text \| json \| yaml \| wide EXAMPLES: $ ao-ai-discover filesystem list
$ ao-ai-discover filesystem list --family cluster $ ao-ai-discover
filesystem list --family local --fs-type ext4 $ ao-ai-discover
filesystem list --family local -o wide

**Example: filesystem extract**

USAGE: ao-ai-discover filesystem extract \[OPTIONS\] \<TARGET> EXAMPLES:
$ ao-ai-discover filesystem extract /dev/sda1 $ ao-ai-discover
filesystem extract /mnt/data $ ao-ai-discover filesystem extract
s3://eu-central-1/company-data $ ao-ai-discover filesystem extract
nfs://nfs-srv01/srv/data

**Example: mount list**

USAGE: ao-ai-discover mount list \[OPTIONS\] OPTIONS: --host \<host>
Limit to mounts on this host --persistence \<kind> boot \| runtime \|
ondemand \| bind --fs-type \<type> Filter by filesystem type --fs-family
\<family> local \| cluster \| network \| object EXAMPLES: $
ao-ai-discover mount list --host db-01 --persistence boot $
ao-ai-discover mount list --fs-type cifs $ ao-ai-discover mount list
--fs-family network

**ao-ai-programme**

Multi-project management. A **programme** is a collection of related

projects (asset catalogues, governance scope); a **project** is an

individual execution unit with its own resources, timeline, and critical
path.

ao-ai-programme ├── programme │ ├── list List programmes │ ├── create
Create a new programme │ ├── show Show programme details │ ├── delete
Delete a programme │ └── projects List projects in a programme ├──
project │ ├── list List projects (filterable by programme) │ ├── create
Create a new project │ ├── show Show project details │ ├── update Update
project metadata │ ├── delete Delete a project │ ├── start Mark a
project as active │ ├── pause Pause an active project │ ├── complete
Mark a project as complete │ └── status Show project execution status
├── asset-catalogue │ ├── attach Attach an asset catalogue to a
programme │ ├── detach Detach │ └── list List catalogues attached to a
programme ├── governance │ ├── policy Manage governance policies │ └──
audit Show audit log └── critical-path └── show Show the critical path
for a project's execution graph

**Example: programme create**

USAGE: ao-ai-programme programme create \[OPTIONS\] \<NAME> OPTIONS:
--description \<text> --owner \<user> --start-date \<date> --end-date
\<date> --tag \<tag> Repeatable EXAMPLE: $ ao-ai-programme programme
create "Q3-DC-Migration" \\ --owner alice@example.com \\ --start-date
2026-05-01 \\ --end-date 2026-09-30

**orc-protect**

Backup and disaster recovery planning. Consumes the three-layer asset

graph to produce restore plans for each of the four scenarios

(content-only, recreate-then-restore, mount-and-restore, cross-family).

orc-protect ├── plan │ ├── content Generate a content-only restore plan
│ ├── recreate Generate a recreate-then-restore plan │ ├── remount
Generate a mount-and-restore plan │ ├── migrate Generate a cross-family
migration plan │ └── validate Validate a plan against the current asset
state ├── policy │ ├── list List protection policies │ ├── create Create
a policy │ ├── apply Apply a policy to a filesystem or host │ └── audit
Show policy compliance status ├── snapshot │ ├── create Trigger a
snapshot via the underlying fs │ ├── list List snapshots for a
filesystem │ ├── delete Delete a snapshot │ └── restore Restore from a
snapshot ├── target │ ├── list List backup targets │ ├── add Add a new
target │ └── verify Verify target reachability └── status └── show Show
protection status

**Example: plan recreate (the canonical three-layer use case)**

USAGE: orc-protect plan recreate --filesystem \<ID> \[OPTIONS\] OPTIONS:
--filesystem \<id> Source filesystem --target-device \<dev> Block device
on the target host --target-host \<host> Target host --restore-from
\<src> Backup target to restore content from -o, --output \<fmt> text \|
yaml \| json — yaml is the executable plan format EXAMPLE: $ orc-protect
plan recreate \\ --filesystem fs-abc123 \\ --target-device /dev/sda1 \\
--target-host new-db-01 \\ --restore-from backup-target-prod \\ -o yaml
\> plan.yaml

The output plan has three sections, one per layer:

plan_kind: recreate_then_restore filesystem_id: fs-abc123 target: host:
new-db-01 device: /dev/sda1 steps: - layer: filesystem-self action:
recreate command: mkfs.ext4 -U 8a7d3b6c... -L data-vol -b 4096 -I 256
/dev/sda1 - layer: mount action: register fstab_entry: \|
UUID=8a7d3b6c... /var/lib/postgresql/15/main ext4
rw,noatime,nodiratime,data=ordered 0 2 - layer: mount action: mount
mount_point: /var/lib/postgresql/15/main - layer: content action:
restore source:
backup-target-prod://snapshots/fs-abc123/2026-04-07T03:00:00Z
destination: /var/lib/postgresql/15/main method: rsync --archive --acls
--xattrs --hard-links --sparse

This is the load-bearing example of why the three-layer model matters:

the plan can only be generated correctly when all three layers are

queryable separately in the asset graph.

**ao-ai-migrate**

Data and workload migration. Like orc-protect plan but for moving

rather than restoring.

ao-ai-migrate ├── plan │ ├── homogeneous Migrate within the same family
(ext4→ext4 on new disk) │ ├── heterogeneous Migrate across families
(S3→CephFS, NFS→GPFS) │ ├── lift-and-shift Migrate VM/workload + its
filesystems together │ └── validate Validate a migration plan ├──
workflow │ ├── assess Assess source readiness │ ├── ddl Generate target
schema (database migrations) │ ├── data Run the data copy phase │ ├──
validate Verify target equivalence after data copy │ └── cutover Switch
traffic from source to target ├── source │ ├── list List discovered
sources │ └── analyse Run an assessment against a source ├── target │
├── list List configured targets │ ├── provision Provision a new target
│ └── teardown Tear down a target after rollback └── status └── show
Migration job status

**Example: plan heterogeneous**

USAGE: ao-ai-migrate plan heterogeneous --source \<ID> --target \<ID>
\[OPTIONS\] OPTIONS: --source \<id> Source filesystem id --target \<id>
Target filesystem id (must already exist) --map-encryption \<yes\|no>
Map source encryption to target --map-permissions \<yes\|no> Best-effort
permission mapping --tag-mode \<mode> xattr \| object-tags \| none
--copy-method \<method> rsync \| rclone \| s3-sync \| custom-script
EXAMPLE: S3 to CephFS migration $ ao-ai-migrate plan heterogeneous \\
--source fs-s3-company-data \\ --target fs-cephfs-company-data \\
--map-encryption yes \\ --tag-mode xattr

The migration plan contains: source-layer-1 read, target-layer-1 prep

verification, content copy, post-copy verification, cleanup phase.

**orc-recovery**

Standalone disaster recovery execution. Consumes plans produced by

\`orc-protect plan\` and executes them step-by-step. Designed to run in

air-gapped DR sites where the rest of the AO platform isn't necessarily

available.

orc-recovery ├── plan │ ├── load Load a plan from yaml/json file │ ├──
show Show the loaded plan │ ├── validate Validate the plan against the
current host │ └── estimate Estimate execution time and resource needs
├── execute │ ├── all Execute the entire plan │ ├── step Execute one
named step │ ├── from Execute from a specific step onwards │ └── until
Execute up to (but not including) a specific step ├── verify │ ├──
filesystem Verify the recreated fs matches the source spec │ ├── content
Verify content integrity post-restore │ └── mount Verify mount points
are active ├── rollback │ ├── prepare Prepare a rollback point │ ├──
execute Execute a rollback │ └── list List available rollback points ├──
status │ ├── show Show current execution status │ └── log Show execution
log └── system ├── list List the 55 known DR systems ├── describe Show
details for one DR system └── health Health check the local system

**Example: execute all**

USAGE: orc-recovery execute all \[OPTIONS\] \<PLAN_FILE> OPTIONS:
--confirm Require interactive confirmation per step --dry-run Show what
each step would do, don't run --skip-validation Skip pre-execution
validation --resume-from \<step> Resume from a specific step (after a
previous failure) --log-file \<path> Write detailed log to a file
EXAMPLES: $ orc-recovery execute all plan.yaml $ orc-recovery execute
all plan.yaml --dry-run $ orc-recovery execute all plan.yaml
--resume-from restore-content

**Cross-CLI patterns**

**Output format consistency**

All six CLIs accept \`-o text\` (default), \`-o json\`, \`-o yaml\`, and

\`-o wide\`. Wide includes more columns than the default.

**Error exit codes**

|          |                               |
|----------|-------------------------------|
| **Code** | **Meaning**                   |
| 0        | Success                       |
| 1        | General error                 |
| 2        | Invalid usage / bad arguments |
| 3        | Resource not found            |
| 4        | Permission denied             |
| 5        | Backend unavailable           |
| 6        | Plan validation failed        |
| 7        | Step execution failed         |
| 8        | Verification failed           |

**Confirmation prompts**

Destructive operations (\`delete\`, \`cutover\`, \`rollback execute\`)
default

to requiring \`--yes\` to skip the interactive prompt.

**Streaming output**

For long-running operations (\`content walk\`, \`protect plan
validate\`,

\`recovery execute all\`), all six CLIs stream progress to stderr while

keeping stdout reserved for the final structured result.

**Configuration file location**

All six CLIs read \`\~/.ao/config.yaml\` by default. Override with

\`--config \<path>\` or the \`AO_CONFIG\` environment variable.

**Implementation notes**

These CLIs do not yet exist in the \`ao\` workspace — they live

in separate repositories that this design document is meant to guide.

Each CLI is a binary in its own repo, but they all depend on:

> • \`ao-cli-common\` — for \`GlobalArgs\`, \`Timer\`, \`examples!{}\`,
> \`KUBECTL_HELP_TEMPLATE\`
>
> • \`asset\` — for the asset graph types
>
> • \`discover-fs-core\` — for the three-layer extractor traits
>
> • \`discover-fs-mounts-linux\`, \`discover-fs-local-linux\` and
> the

per-family extractor crates — for actual extraction work

When the CLIs are built (multi-session work, scheduled per the

discover-engines roadmap), they should follow this specification

exactly so that the platform feels like one coherent product family

rather than six independent tools.

The skeleton CLIs in the existing workspace

(\`discover-network\`/\`-storage\`/\`-fabric\`/\`-cloud\` from prior
sessions)

already follow the kubectl convention. They serve as the working

pattern for how each AO platform CLI's subcommand tree should be
structured.

---

## Annex B — AOAI CLI + Data Services Design (formerly aoai-cli-and-data-services-design.md)

> **Notice (2026-05-13):** This annex preserves the original AOAI
> CLI + Data Services Design as written before the 2026-05-07
> `ao-`-prefix purge. The `aoai` and `ao-ai-*` CLI names below are
> the pre-purge originals; the current platform CLI is `aoctl
> <product>` (e.g. `aoctl dsc`, `aoctl mig`). Service designs are
> unchanged; only the binary names have shifted.

**AO Platform**

AO Platform — Data Services & \`aoai\` CLI Design

AOmation GmbH

April 2026

**AO Platform — Data Services & \`aoai\` CLI Design**

**Status:** design, pre-implementation

**Scope:** the six data services (backup, archive, restore, recover,
replicate, migrate) and the unified \`aoai\` CLI that exposes them

**Date:** 2026-04-09

**Author:** Claude (sandbox session)

**1. Problem statement**

Today the archive layer has one coarse primitive: \`run_protection_job\`
packs sources into a v2 archive set, and \`execute_recovery_plan\`
restores them. There is no distinction between short-retention backup
and long-retention archive. There is no file-level restore. There is no
replicate or migrate. And there is no top-level user-facing CLI —
\`archive\` operates at the archive-layer level and knows nothing
about snapshots, policies, or schedules.

Bernd's framing: the platform needs six data services, each with a CLI
verb under \`aoai\`:

aoai backup short-retention, fast-restore, snapshot-based aoai archive
long-retention, compliance, immutable, OAIS-sealed aoai restore reverse
of backup / file-level or whole-fs aoai recover reverse of archive /
disaster recovery with plans and runbooks aoai replicate continuous
source → target pipeline aoai migrate one-shot source → target move with
source abandonment

And each CLI verb decomposes into a pipeline of smaller steps. Example:
\`aoai backup fs \<source>\` is **discover fs → create snapshot → pack
snapshot into OAIS container → stage or ship**.

**2. What the six services actually mean**

These words get used sloppily. Here's the precise definition I'm using,
and how each differs from the others:

**2.1 backup**

> • Purpose: operational recovery. "Restore last night's data because
> someone deleted a file."
>
> • Retention: short (days to weeks).
>
> • Storage: fast, usually nearby, often the same datacenter.
>
> • Integrity guarantees: content hash per file, Merkle chain over runs.
>
> • Mutability: backups can be pruned, retention-swept, compacted.
>
> • Frequency: high — hourly, daily.
>
> • Restore target: the original location, a nearby scratch dir, or
> file-by-file.
>
> • Seal: no OAIS seal required.
>
> • User expectation: "it just works, I don't think about it."

**2.2 archive**

> • Purpose: compliance, legal hold, long-term historical record.
>
> • Retention: long (years to decades).
>
> • Storage: cold, often immutable tier (WORM / object-lock / tape).
>
> • Integrity guarantees: everything backup has plus cryptographic seal,
> plus tamper-evident per-container integrity trees.
>
> • Mutability: immutable. Cannot be pruned without explicit legal
> action.
>
> • Frequency: low — monthly, quarterly, or event-driven.
>
> • Restore target: usually a staging area for review, not the
> production system.
>
> • Seal: OAIS seal required.
>
> • User expectation: "I have to be able to produce this in ten years if
> a regulator asks."

**2.3 restore**

> • Purpose: reverse of a backup.
>
> • Granularity: file, directory, or whole filesystem.
>
> • Source of truth: a specific recovery point in a backup set.
>
> • Target: caller-specified; can be the original location or elsewhere.
>
> • Not the same as recover: restore is scoped to one backup set and
> typically one filesystem or file path. Recover is scoped to a whole
> system or service.

**2.4 recover**

> • Purpose: reverse of an archive, or disaster recovery of a whole
> system.
>
> • Granularity: whole service or whole datacenter footprint.
>
> • Source of truth: one or more archive sets, selected via a
> \`RecoveryPlan\`.
>
> • Target: a new or rebuilt environment.
>
> • Orchestration required: multi-filesystem, dependency-ordered, with
> runbook steps and success criteria.
>
> • Already partially built: \`orc-recovery::execute_recovery_plan\`
> does this.

**2.5 replicate**

> • Purpose: keep a target set continuously in sync with a source set.
>
> • Cardinality: one source, one or more targets.
>
> • Mode: pipeline, not point-in-time. A replicate job runs continuously
> or on a frequent schedule and ships incremental segments as they land.
>
> • Source survives: the source set is not modified; replication is
> read-only on the source.
>
> • Use cases: geo-redundancy, hot standby for a DR site, cross-region
> backup.
>
> • Consistency model: eventual. The target catches up to the source
> with bounded lag.

**2.6 migrate**

Migrate is a **three-phase lifecycle**, not a single operation. A
migration job is opened with \`initial\`, advanced zero or more times
with \`incremental\`, and closed with \`cutover\`. Between phases the
migration job is persistent state — the source is still the production
system, the target is a catching-up shadow copy, and the job knows where
the last phase left off.

> • Purpose: move a production workload from one source to another with
> minimum downtime, ending with the target becoming productive and the
> source archived.
>
> • Cardinality: one source, one target. (Many-to-one consolidation or
> one-to-many fan-out are separate tools.)
>
> • Lifecycle phases:

1\. **\`initial\`** — first full copy. Source stays productive
throughout; this is the bulk transfer. Runs while the source is live and
handling user traffic. Analogous to the first rsync or the first Oracle
RMAN duplicate.

2\. **\`incremental\`** — any number of follow-up runs that ship only
what changed since the previous phase (initial or the last incremental).
Each incremental narrows the gap between source and target. Callers
typically run these on a schedule (hourly, daily) over the weeks leading
up to cutover.

3\. **\`cutover\`** — the final switch. Does the last incremental (to
catch anything since the previous incremental), then **swaps roles**:
target becomes productive, source is taken out of service and archived
(not deleted). After cutover, the source is an \`ao-ai-archive\` set;
the target is the new production.

> • Source status across phases: productive during initial and
> incremental, archived after cutover.
>
> • Transformation allowed: yes. Unlike replicate (which keeps bytes
> identical), migrate can change schema, re-chunk, re-encrypt, or
> convert format. The transformation is defined once at initial time and
> applied consistently across all phases.
>
> • State persistence: a migrate job has durable state between phases.
> The job record tracks the source, the target, the phase history, the
> last-shipped watermark, the transformation profile, the cutover plan.
> Stored in a migration job catalog similar to the backup catalog.
>
> • Cancellation: allowed at any point before cutover. A cancelled job
> leaves the source productive and the target in whatever partial state
> it reached. After cutover, a migration can only be reversed by running
> a new migration in the opposite direction.
>
> • Use cases: hardware refresh with weeks of runway, cloud
> lift-and-shift, storage vendor change, v1→v2 archive format upgrade,
> datacenter moves.
>
> • Related existing code: \`ao-ai-migrate\` crate already exists (\~14K
> lines from the compacted transcript, covering
> "Assess→DDL→Data→Validate→Cutover" per the memory notes). Need to
> inventory it to see how much of this lifecycle is already implemented.

**Why migrate is not replicate.** Replication is forever; migration has
a defined end. Replication keeps bytes identical; migration can
transform. Replication never switches roles; migration's whole point is
the role switch at cutover. A migration that never cuts over becomes a
replication pipeline — there's a conceptual bridge but not an
operational one.

**Why migrate is not backup-then-restore.** A backup-then-restore cycle
leaves the source productive and the target as a point-in-time snapshot.
Migration leaves the target productive and the source archived. The data
flow is similar but the end states are opposite.

**2.7 Summary table**

|             |               |             |                         |          |                           |
|-------------|---------------|-------------|-------------------------|----------|---------------------------|
| **Service** | **Retention** | **Mutable** | **Source status after** | **Seal** | **Orchestration**         |
| backup      | short         | yes         | productive              | no       | none                      |
| archive     | long          | no          | productive              | yes      | none                      |
| restore     | —             | —           | productive              | no       | none                      |
| recover     | —             | —           | productive              | no       | plan-driven               |
| replicate   | —             | no          | productive              | no       | continuous pipeline       |
| migrate     | —             | —           | \*\*archived\*\*        | no       | \*\*3-phase lifecycle\*\* |

**3. Current code inventory**

What exists, what needs building, what needs renaming.

**3.1 What exists**

|                            |                                        |                                             |
|----------------------------|----------------------------------------|---------------------------------------------|
| **Crate**                  | **Purpose**                            | **Status**                                  |
| \`aip-types\`           | v2 schema                              | ✅ complete                                  |
| \`aip-content\`         | content refs, hashes                   | ✅                                           |
| \`aip-merkle\`          | Merkle trees, chain                    | ✅                                           |
| \`aip-container\`       | tar/zip container format               | ✅                                           |
| \`aip-package\`             | set-txlog writer/reader                | ✅                                           |
| \`aip-pack\`            | pack orchestration + walker            | ✅                                           |
| \`aip-reader\`          | audit API                              | ✅                                           |
| \`aip-unpack\`          | restore walker (whole-fs)              | ✅                                           |
| \`aip-oais\`            | OAIS seal/finalize                     | ✅                                           |
| \`aip-storage-adapter\` | Storage trait routing                  | ✅                                           |
| \`retention-storage\`   | Storage trait + PosixStorage           | ✅                                           |
| \`retention-object\`    | object storage backend                 | ✅                                           |
| \`orc-protect\`            | policy + layers + run_protection_job   | ✅                                           |
| \`orc-recovery\`           | plan + runbook + execute_recovery_plan | ✅                                           |
| \`archive-cli\`         | low-level CLI (\`archive\` binary)  | ✅                                           |
| \`discover-fs\`         | filesystem discoverer                  | ✅ (pre-existing)                            |
| \`ao-ai-migrate\`          | migration tooling                      | ⚠️ exists (\~14K lines) but needs inventory |

**3.2 What's missing**

|                                              |                                                     |
|----------------------------------------------|-----------------------------------------------------|
| **Need**                                     | **Crate to build or modify**                        |
| Snapshot primitive with pluggable provider   | new \`ao-ai-snapshot\` crate                        |
| Backup-specific policy distinct from archive | extend \`orc-protect\` or new \`ao-ai-backup\`      |
| File-level restore (path selector)           | extend \`aip-unpack\`                            |
| Replication pipeline                         | new \`ao-ai-replicate\` crate                       |
| Top-level unified CLI dispatcher             | new \`aoai-cli\` crate with \`aoai\` binary      |
| Policy YAML loader/saver                     | new \`ao-ai-policy-yaml\` or inside \`orc-protect\` |
| Schedule runner (cron-like for backup)       | new \`ao-ai-schedule\` crate (out of scope for now) |

**3.3 What needs renaming**

> • \`archive-cli\` → stays, but its binary could be renamed from
> \`archive\` to something that signals "low-level archive-layer CLI"
> — my suggestion: \`aoail\` (AO AI archive layer). Keep the crate and
> keep the binary as an expert tool. \`aoai archive\` is the user-facing
> command; \`aoail\` is the debug/inspect tool for people who know the
> set layout.

**4. The \`aoai\` CLI — shape and structure**

**4.1 Single binary or multiple binaries?**

**Decision:** single binary \`aoai\` with clap subcommands, living in a
new \`aoai-cli\` crate.

**Reasons:**

> • One place to version, one place to ship, one \`--help\` tree, one
> \`--elapsed\` flag with consistent semantics
>
> • kubectl's precedent: \`kubectl get\`, \`kubectl create\`, \`kubectl
> delete\` are all one binary
>
> • The compacted transcript memory note says to follow kubectl
> conventions
>
> • The \`archive\` binary already works this way and we can reuse
> \`ao_cli_common::{GlobalArgs, Timer, KUBECTL_HELP_TEMPLATE,
> examples}\`

**4.2 Command tree**

aoai ├── discover (delegates to discover-\* crates) │ ├── fs \<path>
filesystem discovery → AOFS file │ ├── cloud \<provider> cloud asset
discovery │ ├── fabric \<fabric> SAN/fabric discovery │ └── network
\<cidr> network discovery │ ├── backup (new ao-ai-backup crate) │ ├── fs
\<source> filesystem backup pipeline │ │ \[--target \<storage>\] target
storage; defaults to staging FS │ │ \[--snapshot-provider \<kind>\]
snapshot provider (auto, lvm, zfs, none) │ │ \[--retention-days N\]
retention window (default 30) │ │ \[--set-id \<id>\] override generated
set id │ │ \[--parallel N\] parallel filesystem packing (default 1) │ │
│ ├── db \<connection> database backup (future) │ ├── vm \<vm-id>
virtual machine backup (future) │ └── list list backup sets in a staging
area │ ├── archive (new ao-ai-archive crate, wraps protect+oais) │ ├──
fs \<source> filesystem archive (backup + OAIS seal) │ │ \[--target
\<storage>\] │ │ \[--retention-years N\] (default 10) │ │ \[--seal-key
\<key-id>\] seal signing key identifier │ │ \[--tier \<tier>\] storage
tier (worm, object, tape) │ │ │ ├── verify \<set> verify archive
integrity + seal │ └── list list archive sets │ ├── restore (new
orc-restore crate, wraps unpack) │ ├── fs \<set> \<target>
whole-filesystem restore │ │ \[--at-tx N \| --at-run \<id> \| --at
\<timestamp>\] │ │ \[--dry-run\] │ │ │ ├── path \<set> \<fs> \<path>
single path restore (file or subdir) │ │ \[--target \<dir>\] where to
land (default: original location) │ │ │ └── list-points \<set> \<fs>
list recovery points │ ├── recover (wraps orc-recovery) │ ├── plan
\<plan.yaml> execute a recovery plan │ │ \[--dry-run\] │ │ │ ├──
plan-validate \<plan.yaml> validate plan structure │ └── status
\<execution-id> check running execution (future) │ ├── replicate (new
ao-ai-replicate crate) │ ├── start \<source> \<target> start a
replication pipeline │ │ \[--mode incremental\|full\] │ │ \[--interval
\<seconds>\] for continuous mode │ │ │ ├── status \<pipeline-id>
replication lag, bytes shipped │ ├── stop \<pipeline-id> stop
replication │ └── list list active replication pipelines │ ├── migrate
(wraps existing ao-ai-migrate) │ │ │ │ Three-phase lifecycle: │ │
initial → incremental (x N) → cutover │ │ A migrate job has persistent
state between phases. │ │ │ ├── fs initial \<source> \<target> open a
new migration job │ │ \[--job-id \<id>\] override generated job id │ │
\[--transform \<profile>\] schema/format transformation │ │
\[--validate\] validate after each phase │ │ │ ├── fs incremental
\<job-id> ship changes since last phase │ │ \[--max-bytes \<n>\] cap
per-run bytes shipped │ │ │ ├── fs cutover \<job-id> final phase: swap
roles + archive source │ │ \[--archive-storage \<backend>\] where to
archive the source (default: WORM) │ │ \[--require-no-lag\] abort if any
bytes are still unshipped │ │ \[--force\] cutover even with warnings │ │
│ ├── fs cancel \<job-id> cancel an open job (pre-cutover only) │ │ │
├── db initial \<source> \<target> database migrations — same lifecycle
│ ├── db incremental \<job-id> │ ├── db cutover \<job-id> │ ├── db
cancel \<job-id> │ │ │ ├── list list all migration jobs with phase state
│ └── status \<job-id> detailed status for one job │ └── audit (inspect
sets, regardless of service) ├── runs \<set> list runs in a set ├──
history \<set> \<fs> per-fs history ├── verify \<set> chain + index
integrity └── transactions \<set> \<fs> txlog dump

Global flags (inherited from \`ao_cli_common::GlobalArgs\`):

> • \`--elapsed/-e\` — print wall-clock elapsed time
>
> • \`--verbose/-v\` (repeatable) — log level
>
> • \`--quiet/-q\` — suppress non-error output

**4.3 Help tree example**

$ aoai --help AO Platform CLI ... Commands: discover Asset discovery
(filesystem, cloud, fabric, network) backup Short-retention operational
backups archive Long-retention compliance archives with OAIS seal
restore File-level or whole-filesystem restore from backup recover
Disaster recovery with plans and runbooks replicate Continuous
source-to-target replication migrate One-shot migration with source
abandonment audit Inspect and verify archive sets $ aoai backup --help
Short-retention operational backups ... Commands: fs Filesystem backup
db Database backup (not yet implemented) vm Virtual machine backup (not
yet implemented) list List backup sets $ aoai backup fs --help
Filesystem backup pipeline: discover → snapshot → pack → stage/ship ...
Arguments: \<SOURCE> Source directory to back up Options: --target
\<STORAGE> Target storage (default: staging FS) --snapshot-provider
\<KIND> Snapshot provider (auto, lvm, zfs, btrfs, none) --retention-days
N Retention window in days (default: 30) --set-id \<ID> Override
generated set id --parallel N Number of filesystems packed in parallel
-e, --elapsed Print elapsed time -h, --help Print help

**5. The \`aoai backup fs\` pipeline in detail**

This is the first command we'll build end-to-end. Everything else
follows the same pattern.

**5.1 Pipeline stages**

aoai backup fs \<source> 1. parse args + load config 2. resolve snapshot
provider (auto-detect or explicit) 3. take snapshot of \<source> -
returns a SnapshotHandle with a path (may be the same path if
walker-only, or a bind mount, or an LVM snapshot mount point) - drop the
handle releases the snapshot 4. discover filesystem inside snapshot -
calls discover-fs::walk_filesystem or its AOFS-emitting form -
produces the walker's Vec\<AppendSource> with content bytes 5. assemble
SIP - wraps the sources into a SubmissionInformationPackage 6. pack into
v2 archive set - calls aip-pack::pack_initial_to_set (first run) or
pack_append_to_set (subsequent runs) - produces set-txlog segment +
containers + set-index 7. stage or ship - if --target provided, uses the
storage adapter to upload - else writes to staging FS at a well-known
location 8. release snapshot (SnapshotHandle::drop) 9. emit run summary
- RunReport: run_id, segment_seq, bytes_in, bytes_stored, files_touched,
files_deleted, elapsed, target_location 10. update backup catalog -
append to \<staging>/catalog.json so 'aoai backup list' works

**5.2 Pipeline code shape**

// New crate: ao-ai-backup/src/lib.rs pub struct BackupFsRequest { pub
source: PathBuf, pub set_id: Option\<SetId>, pub snapshot_provider:
SnapshotProviderKind, pub retention_days: u32, pub target: BackupTarget,
pub operator: String, } pub enum BackupTarget { /// Write to the staging
FS at a conventional location Staging { staging_root: PathBuf }, ///
Write to a Storage-backed target (POSIX, object, WORM) Storage {
staging_dir: PathBuf, // local scratch storage: Arc\<dyn Storage>,
prefix: String, }, } pub enum SnapshotProviderKind { Auto, // probe
filesystem type and pick Lvm, Zfs, Btrfs, WalkerOnly, // no snapshot,
torn reads possible } pub struct BackupFsReport { pub run_id: RunId, pub
segment_seq: u64, pub files_touched: u64, pub files_deleted: u64, pub
bytes_in: u64, pub bytes_stored: u64, pub elapsed_ms: u128, pub
set_location: String, pub snapshot_used: String, // provider name } pub
fn run_backup_fs(req: BackupFsRequest) -> Result\<BackupFsReport,
BackupError> { // 1. Resolve provider let provider =
resolve_snapshot_provider(&req.snapshot_provider, &req.source)?; // 2.
Take snapshot let snapshot = provider.create_snapshot(&req.source)?; //
3. Walk snapshot let walk =
ao_aip_pack::walker::walk_filesystem(snapshot.path())?; // 4. Determine
set location and initial-vs-append let (set_location, is_initial) =
determine_target_state(&req)?; // 5. Build the pack request let
fs_locator = "fs-root".to_string(); // or derive from source let
filesystem_id = FilesystemId::new("fs-root"); // 6. Pack let pack_result
= if is_initial { pack_initial_to_set(InitialPackRequest { ... })? }
else { pack_append_to_set(AppendPackRequest { ... })? }; // 7. Ship via
storage adapter if target is remote match &req.target {
BackupTarget::Staging { .. } => { /\* already on disk \*/ }
BackupTarget::Storage { .. } => { upload_set(&pack_result,
&req.target)?; } } // 8. Update backup catalog append_to_catalog(&req,
&pack_result)?; // 9. Build and return report (snapshot drops here,
releasing) Ok(BackupFsReport { ... }) }

**5.3 CLI wrapper**

// In aoai-cli/src/bin/aoai.rs #\[derive(Subcommand)\] enum BackupCmd
{ Fs { #\[arg(value_name = "SOURCE")\] source: PathBuf, #\[arg(long)\]
target: Option\<String>, #\[arg(long, default_value = "auto")\]
snapshot_provider: String, #\[arg(long, default_value = "30")\]
retention_days: u32, #\[arg(long)\] set_id: Option\<String>,
#\[arg(long, default_value = "1")\] parallel: u32, }, Db { ... }, Vm {
... }, List { ... }, } fn run_backup_fs(args: BackupFsArgs) ->
Result\<(), CliError> { let target = match args.target { Some(t) =>
parse_backup_target(&t)?, None => BackupTarget::Staging { staging_root:
default_staging_path()?, }, }; let req = BackupFsRequest { source:
args.source, set_id: args.set_id.map(SetId::new), snapshot_provider:
parse_snapshot_provider(&args.snapshot_provider)?, retention_days:
args.retention_days, target, operator: current_user_operator_id(), };
let report = ao_ai_backup::run_backup_fs(req)?;
print_backup_report(&report); Ok(()) }

**6. The \`SnapshotProvider\` trait**

The only snapshot abstraction we ship in this arc is the trait and a
walker-only fallback. Real provider implementations come later.

// New crate: ao-ai-snapshot/src/lib.rs pub trait SnapshotProvider: Send
+ Sync { /// Provider name for audit and logs ("lvm", "zfs",
"walker-only"). fn name(&self) -> &'static str; /// Probe whether this
provider can snapshot the given path. /// Checks filesystem type, kernel
modules, permissions. fn can_snapshot(&self, source: &Path) -> bool; ///
Create a snapshot. Returns a handle whose path points at /// the
snapshot's read-only mount. Dropping the handle releases /// the
snapshot (unmounts, deletes LVM snapshot LV, etc). fn
create_snapshot(&self, source: &Path) -> Result\<Box\<dyn
SnapshotHandle>, SnapshotError>; } pub trait SnapshotHandle: Send + Sync
{ /// Path to walk for this snapshot. fn path(&self) -> &Path; ///
Provider name for audit. fn provider_name(&self) -> &'static str; ///
Snapshot identifier for logs (e.g. "lvm-snap-20260409-0915"). fn
snapshot_id(&self) -> &str; // Drop impl releases the snapshot } pub
enum SnapshotError { Unsupported(String), PermissionDenied(String),
Io(std::io::Error), ProviderSpecific(String), } /// Walker-only
fallback: returns a handle pointing at the source /// directly, with no
actual snapshotting. Accepts torn reads. pub struct WalkerOnlyProvider;
impl SnapshotProvider for WalkerOnlyProvider { fn name(&self) ->
&'static str { "walker-only" } fn can_snapshot(&self, \_source: &Path)
-> bool { true } fn create_snapshot(&self, source: &Path) ->
Result\<Box\<dyn SnapshotHandle>, SnapshotError> {
Ok(Box::new(WalkerOnlySnapshotHandle { path: source.to_path_buf(), id:
format!("walker-only-{}", now_rfc3339()), })) } }

Real provider stubs (\`LvmProvider\`, \`ZfsProvider\`,
\`BtrfsProvider\`) all return \`SnapshotError::Unsupported\` until we
implement them properly. The \`Auto\` resolver probes each one and falls
back to \`WalkerOnly\` if none claim the source.

**7. The migrate job state machine**

Migration is the most structurally complex of the six services because
it has persistent state between invocations. This section spells out the
state machine, the job record shape, and the rules each phase enforces.

**7.1 Job states**

┌──────────┐ │ Opened │ ← \`aoai migrate fs initial\` succeeded
└────┬─────┘ (initial bulk transfer complete) │ │ incremental run
succeeds ▼ ┌──────────┐ ┌────────│ Shipping │◀────────┐ │ └────┬─────┘ │
│ │ │ another incremental │ │ │ (loop N times) │ └───────────────┘ │ │
cancel │ ▼ cutover succeeds ┌──────────┐ ┌──────────────┐ │ Cancelled│
Shipping ──►│ Cut Over │ └──────────┘ └──────────────┘ │ │ source is now
an archive set, │ target is productive, job is terminal ▼ (end of job
lifetime)

**State transitions:**

|               |                                           |            |                                                                          |
|---------------|-------------------------------------------|------------|--------------------------------------------------------------------------|
| **From**      | **Trigger**                               | **To**     | **Preconditions**                                                        |
| (nonexistent) | \`aoai migrate fs initial \<src> \<tgt>\` | Opened     | source readable, target writable, no existing job for this source/target |
| Opened        | \`aoai migrate fs incremental \<job-id>\` | Shipping   | job exists, state is Opened                                              |
| Shipping      | \`aoai migrate fs incremental \<job-id>\` | Shipping   | job exists, state is Shipping                                            |
| Opened        | \`aoai migrate fs cutover \<job-id>\`     | Cut Over   | final incremental succeeds, then swap                                    |
| Shipping      | \`aoai migrate fs cutover \<job-id>\`     | Cut Over   | final incremental succeeds, then swap                                    |
| Opened        | \`aoai migrate fs cancel \<job-id>\`      | Cancelled  | job exists                                                               |
| Shipping      | \`aoai migrate fs cancel \<job-id>\`      | Cancelled  | job exists                                                               |
| Cut Over      | —                                         | (terminal) | no transitions out                                                       |
| Cancelled     | —                                         | (terminal) | no transitions out                                                       |

**Rules that fall out of the state machine:**

> • You can't run \`incremental\` or \`cutover\` on a nonexistent job —
> you have to \`initial\` first.
>
> • You can run any number of \`incremental\`s between initial and
> cutover, including zero.
>
> • \`cutover\` always runs a final incremental internally before the
> role swap. If that final incremental would ship more than
> \`--max-bytes\` worth of data and \`--require-no-lag\` is set, cutover
> aborts and the job stays in Shipping.
>
> • Once \`Cut Over\` or \`Cancelled\`, the job is read-only and
> historical. \`aoai migrate list\` still shows it; \`aoai migrate
> status\` still reports; but no new phases can run.
>
> • \`cancel\` is a hard stop. It does not clean up the partial target
> data — that's the operator's call. (Future: \`aoai migrate fs rollback
> \<job-id>\` could undo a cancel by deleting target contents.)

**7.2 The job record**

Persistent state lives in
\`$AOAI_STAGING_ROOT/migrate-jobs/\<job-id>.json\`:

{ "version": 1, "job_id": "mig-job-001", "kind": "fs", "state":
"Shipping", "opened_at": "2026-03-15T10:00:00Z", "source": { "kind":
"fs", "path": "/old/data", "filesystem_id": "fs-old-data" }, "target": {
"kind": "fs", "path": "/new/data", "filesystem_id": "fs-new-data" },
"transform": { "profile": "none", "details": null }, "phases": \[ {
"phase": "initial", "started_at": "2026-03-15T10:00:00Z", "finished_at":
"2026-03-15T14:27:13Z", "state": "Succeeded", "bytes_shipped":
8472619384, "files_shipped": 14821, "watermark": "2026-03-15T14:27:13Z",
"notes": "" }, { "phase": "incremental", "sequence": 1, "started_at":
"2026-03-22T03:00:00Z", "finished_at": "2026-03-22T03:04:08Z", "state":
"Succeeded", "bytes_shipped": 127385019, "files_shipped": 342,
"watermark": "2026-03-22T03:04:08Z", "notes": "" }, { "phase":
"incremental", "sequence": 2, "started_at": "2026-03-29T03:00:00Z",
"finished_at": "2026-03-29T03:03:51Z", "state": "Succeeded",
"bytes_shipped": 89127412, "files_shipped": 287, "watermark":
"2026-03-29T03:03:51Z", "notes": "" } \], "cutover_plan": {
"archive_storage": "storage://worm:/mnt/compliance/archives",
"require_no_lag": true, "planned_at": null, "completed_at": null } }

The \`phases\` array grows monotonically — one entry per run. The
\`watermark\` is an opaque string the transport layer uses to know where
the previous run stopped; for filesystem migrations it's an RFC3339
timestamp of the latest-mtime included, for database migrations it could
be an LSN or a change-log position.

After cutover, two more entries get appended: the final \`incremental\`
(part of cutover internally) and the \`cutover\` entry itself. The
\`cutover_plan.completed_at\` timestamp is filled in, and the state
transitions to \`Cut Over\`. The source is then passed to
\`ao-ai-archive\` which produces an archive set at \`archive_storage\`;
the archive set's URI is recorded in the cutover entry's \`notes\`.

**7.3 The incremental watermark**

The rule for an \`incremental\` run: ship everything that has changed
since the previous phase's \`watermark\`. For filesystem migration,
"changed" means:

> • Files whose mtime \> watermark
>
> • Files that didn't exist at watermark time and exist now
>
> • Files that existed at watermark time and don't exist now (recorded
> as deletions in the transport)

This reuses the \`compute_delta_with_lookup\` machinery from
\`aip-pack\` — the watermark gives us the point-in-time view, the
current source walk gives us the new view, the delta is what we ship.
The only new piece is **remembering the view state between runs**, which
the job record does.

**7.4 Cutover internals**

\`aoai migrate fs cutover \<job-id>\` is not a single-step operation:

1\. Lock the job (prevent concurrent cutover attempts) 2. Run one final
incremental to catch anything since the previous phase - If
--require-no-lag and the delta is non-empty, abort and unlock 3. Suspend
writes on the source - This is the operator's responsibility to enforce
externally (via a maintenance window, DNS change, load balancer cutover)
- We can't actually stop writes — we can only warn if we detect them 4.
Run one more final-final incremental to catch the last few moments -
This should be near-zero work if the operator quiesced the source 5.
Archive the source via ao-ai-archive - Produces a sealed archive set at
the specified archive_storage - The source data itself stays in place;
the archive is a copy 6. Mark the target as productive - Write a marker
file or update a metadata record - Whatever the target system recognizes
as "you're the primary now" 7. Update job record: state = Cut Over,
append phase entries, fill cutover_plan 8. Unlock the job

Step 3 is the honest trouble spot — we can't actually stop writes to the
source because we're not in the source's IO path. The cutover primitive
assumes the operator has quiesced the source externally. The
\`--require-no-lag\` flag catches the case where they forgot, because if
writes are still happening the final incremental will ship nonzero
bytes. In the future we could integrate with source-specific quiesce
mechanisms (database maintenance mode, filesystem freeze, read-only
remount) but that's out of scope.

Step 5 — archiving the source — is why migrate depends on archive. The
cutover phase calls into \`ao-ai-archive\` as a library to produce the
sealed archive set. This is a library dependency, not a shell-out to
another command, because the transport should be able to stream the
source content directly into the archive writer without an intermediate
copy.

**7.5 What this means for the code shape**

\`ao-ai-migrate\` needs at least:

pub enum MigrateJobState { Opened, Shipping, CutOver, Cancelled, } pub
enum MigrateKind { Fs, Db, } pub struct MigrateJob { pub job_id: String,
pub kind: MigrateKind, pub state: MigrateJobState, pub opened_at:
String, pub source: MigrateEndpoint, pub target: MigrateEndpoint, pub
transform: TransformProfile, pub phases: Vec\<PhaseRecord>, pub
cutover_plan: CutoverPlan, } pub fn open_initial(request:
OpenInitialRequest) -> Result\<MigrateJob, MigrateError>; pub fn
run_incremental(job_id: &str, opts: IncrementalOptions) ->
Result\<PhaseRecord, MigrateError>; pub fn run_cutover(job_id: &str,
opts: CutoverOptions) -> Result\<CutoverResult, MigrateError>; pub fn
cancel_job(job_id: &str, reason: &str) -> Result\<(), MigrateError>; pub
fn list_jobs(catalog_root: &Path) -> Result\<Vec\<MigrateJob>,
MigrateError>; pub fn load_job(catalog_root: &Path, job_id: &str) ->
Result\<MigrateJob, MigrateError>; pub fn save_job(catalog_root: &Path,
job: &MigrateJob) -> Result\<(), MigrateError>;

The state machine enforcement happens in \`run_incremental\` (checks
current state is Opened or Shipping, rejects otherwise) and
\`run_cutover\` (same check, plus the final-incremental-then-archive
logic). \`cancel_job\` accepts any non-terminal state.

Whether **the existing \~14K-line \`ao-ai-migrate\` crate already has
this shape** or something different is an open question until I
inventory it. If it's database-migration-centric
(\`Assess→DDL→Data→Validate→Cutover\`) it may already have phases but
with different names, and the CLI wrapper might just need to translate
between the two vocabularies. If it's something else entirely, we might
need a new \`ao-ai-migrate-fs\` crate that coexists with it. I'll know
more after the inventory pass next turn.

**8. The backup catalog**

\`aoai backup list\` needs to work without scanning every set. A JSON
catalog at \`\<staging>/catalog.json\` tracks all backup sets with their
metadata:

{ "version": 1, "sets": \[ { "set_id": "set-home-2026-04-09", "source":
"/home/bernd", "location":
"staging:///archive/staging/set-home-2026-04-09", "created_at":
"2026-04-09T08:15:00Z", "last_run_at": "2026-04-09T08:15:32Z",
"run_count": 1, "retention_days": 30, "retention_expires_at":
"2026-05-09T08:15:00Z", "bytes_stored": 8472619, "snapshot_provider":
"walker-only" } \] }

Catalog is updated after each successful backup. Retention sweep
(future) walks the catalog, finds expired sets, deletes them.

**9. Implementation phases**

**Phase 1** (next turn): aoai shell + backup fs end-to-end

> • \`ao-ai-snapshot\` crate: trait + \`WalkerOnlyProvider\` + stubs
>
> • \`ao-ai-backup\` crate: \`run_backup_fs\` + \`BackupFsRequest\` +
> catalog helpers
>
> • \`aoai-cli\` crate: \`aoai\` binary with full command tree
> skeleton, real impls for \`backup fs\`, \`restore fs\`, \`audit \*\`,
> stubs for the rest
>
> • Goal: \`aoai backup fs /tmp/src\` and \`aoai backup list\` work
> end-to-end

**Phase 2:** \`aoai restore path\` (file-level restore)

> • Extend \`aip-unpack\` with \`restore_path_v2(set, fs, path,
> target)\` that folds history, walks to the target path only, applies
> to target
>
> • Wire through \`aoai restore path\`

**Phase 3:** \`aoai archive fs\` and \`aoai archive verify\`

> • New \`ao-ai-archive\` crate that wraps
> \`orc-protect::run_protection_job\` +
> \`aip-oais::{finalize_manifest, seal_manifest}\`
>
> • Wire through \`aoai archive fs\` + \`aoai archive verify\`
>
> • Retention is years not days; immutable by convention; seal is
> mandatory

**Phase 4:** \`aoai recover plan\` with YAML loader

> • YAML schema for \`RecoveryPlan\` (we already have the Rust type)
>
> • Loader in \`orc-recovery\` or new \`orc-recovery-yaml\` crate
>
> • Wire through \`aoai recover plan path/to/plan.yaml\`

**Phase 5:** \`aoai replicate start/stop/status/list\`

> • New \`ao-ai-replicate\` crate
>
> • Needs a state store for pipeline metadata (sqlite? ron file?)
>
> • Needs a runner loop (tokio? background thread?)
>
> • This is the biggest of the remaining phases

**Phase 6:** \`aoai migrate fs/db\`

> • Integrate the existing \`ao-ai-migrate\` crate as a library
> dependency
>
> • Map its API surface to the CLI verbs
>
> • This is scope-unknown until I inventory \`ao-ai-migrate\`

**Phase 7:** Cleanup

> • Rename \`archive\` binary to \`aoail\` (or keep both as aliases)
>
> • Update \`aip-foundation\` bundle to include the new crates
>
> • End-to-end smoke test script that runs one command from every verb
>
> • Update any README mentioning only \`archive\`

**10. Open questions for Bernd**

I have tentative answers for these but want to confirm before
committing.

**Q1. \`aoai\` vs \`aoai-cli\` — the binary name.**

I'm proposing the crate be called \`aoai-cli\` to match the naming of
other CLI crates (\`archive-cli\`, \`discover-fs\`), with the
binary inside being \`aoai\`. Alternative: crate \`ao-aoai\` with binary
\`aoai\`. Or: crate \`aoai-cli\` breaking the \`ao-\` prefix convention.
Pick one.

**Q2. Backup vs archive — which one is the default for \`aoai
protect\`?**

Bernd's framing has six verbs, but there's also an existing
\`orc-protect\` crate. Is \`aoai protect\` a synonym for \`aoai backup +
aoai archive\`, or is it something else (a scheduled policy runner)? I'd
suggest **removing \`protect\` from the user-facing CLI** and keeping it
as a library primitive only. The user-facing verbs are backup and
archive; protect is the underlying mechanism.

**Q3. Default staging FS location.**

The current plan is \`$AOAI_STAGING_ROOT\` environment variable,
defaulting to \`/var/lib/aoai/staging\` if unset. Is there a preferred
convention? In a clustered deployment, this would be a shared filesystem
mount.

**Q4. Snapshot provider auto-detection order.**

When \`--snapshot-provider auto\` is passed, I'm planning to probe in
order: ZFS (check for \`zfs_t\` filesystem), btrfs (check for
\`btrfs_t\`), LVM (check \`/sys/block\` for LVM PV), then fall back to
walker-only. Is that the right order?

**Q5. Catalog format.**

JSON or msgpack? I'm leaning toward JSON for \`catalog.json\` so it's
human-inspectable, matching the way staging records already work in
\`aip-oais\`. The archive layer itself uses msgpack for
machine-facing bytes (set-txlog segments, set-index) but JSON for
control-plane metadata (staging records, catalog). Is that consistent?

**Q6. \`aoai backup fs\` with multiple sources.**

The current CLI sketch takes one \`\<SOURCE>\` argument. Should it
accept multiple positional arguments so you can do \`aoai backup fs
/home /etc /var\`? I'd say yes, with all of them going into one backup
set as separate filesystems. The CLI parses each path, builds a
\`FilesystemPackInput\` per path with its own \`fs_locator\`, and the
walker runs per-path. Confirm.

**Q7. Partial success semantics.**

If \`aoai backup fs /home /etc\` and \`/etc\` fails (permission denied
on some file), does the whole command fail, or does \`/home\` succeed
and \`/etc\` get reported as failed? I'd say per-filesystem partial
success: report each filesystem's result separately, exit code is 0 if
all succeeded, 1 if any failed.

**Q8. What does \`ao-ai-migrate\` currently cover?**

The transcript says \~14K lines and mentions
"Assess→DDL→Data→Validate→Cutover" which sounds database-shaped. I'll
inventory it next turn and see if filesystem migration is in scope or if
I need to add it.

**Q9. Should \`aoai discover\` delegate to the existing
\`discover-fs\` binary, or link it in as a library?**

Linking avoids a process boundary and shares the \`--elapsed\` timer
correctly. Delegation is simpler and lets the existing binary evolve
independently. I'd suggest linking.

**Q10. How do we distinguish "backup set" from "archive set" on disk?**

Currently a v2 archive set is a directory with \`set-txlog/\`,
\`\<fs>/containers/\`, \`set-index.msgpack\`, etc. For backup and
archive we could:

> • Option A: use the same layout for both, distinguished only by the
> catalog (backup catalog vs archive catalog)
>
> • Option B: add a \`set.type = "backup"\|"archive"\` field to the
> set-index
>
> • Option C: use different top-level directories
> (\`/var/lib/aoai/backups/\` vs \`/var/lib/aoai/archives/\`)

I'd suggest **all three** — same layout for maximum code reuse, a type
field in the index for quick identification, different top-level dirs
for operational clarity.

**11. What doesn't exist yet (non-goals for this arc)**

To keep the scope honest:

> • Schedule runner (cron-like). Backup jobs have to be triggered
> externally for now.
>
> • Retention sweep job (finds expired backups and deletes them).
>
> • Authentication/authorization. \`aoai\` assumes the current user has
> access.
>
> • Multi-node coordination. Backup runs on the node where it's
> launched.
>
> • GUI. CLI only.
>
> • Metric export (Prometheus, OpenTelemetry). Exit code and stdout
> only.
>
> • Configuration files. Everything is CLI args or env vars.

Each of these is a reasonable future phase.

**12. Definition of done for this arc**

The arc is complete when all of the following work end-to-end:

# Backup aoai backup fs /tmp/src aoai backup fs /tmp/src --target
storage://posix:/mnt/nfs/backups aoai backup list aoai backup fs /home
/etc /var --retention-days 7 # Restore aoai restore fs \<set>
/tmp/restored aoai restore fs \<set> /tmp/restored --at-tx 5 aoai
restore path \<set> fs-root /home/bernd/foo.txt --target
/tmp/recovered.txt aoai restore list-points \<set> fs-root # Archive
aoai archive fs /srv/data --retention-years 10 --tier worm aoai archive
verify \<set> aoai archive list # Recover aoai recover plan
/etc/aoai/plans/tier1-dr.yaml aoai recover plan-validate
/etc/aoai/plans/tier1-dr.yaml --dry-run # Replicate aoai replicate start
/var/lib/aoai/backups/set-xyz storage://s3/bucket/prefix aoai replicate
status \<pipeline-id> aoai replicate list aoai replicate stop
\<pipeline-id> # Migrate — three-phase lifecycle aoai migrate fs initial
/old/data /new/data --transform none # ... weeks of regular
incrementals, typically scheduled ... aoai migrate fs incremental
mig-job-001 aoai migrate fs incremental mig-job-001 aoai migrate fs
incremental mig-job-001 # ... finally, the cutover window ... aoai
migrate fs cutover mig-job-001 --require-no-lag # After cutover:
/old/data is an archive set, /new/data is productive aoai migrate list
aoai migrate status mig-job-001 # Audit (works against any set) aoai
audit runs \<set> aoai audit verify \<set> aoai audit history \<set>
fs-root aoai audit transactions \<set> fs-root # Discover aoai discover
fs /mnt/data

Plus:

> • \`aoai --help\` and every subcommand level showing the kubectl-style
> help with examples
>
> • \`aoai --elapsed \<any-command>\` printing the wall-clock time
>
> • Unit tests for all new crate primitives
>
> • At least one end-to-end integration test per user-facing command
> that hits the real filesystem and verifies the expected artifacts

**Test count target:** 625 (current) + 9 (snapshot) + 15 (backup) + 8
(aoai dispatch) + 10 (restore path) + 8 (archive wrapper) + 5 (recover
yaml) + 12 (replicate) + \~ = **\~700+ tests**. We'll land this
incrementally over phases 1-6.

---

## Annex C — User Guide (formerly aoai-user-guide.md)

> **Notice (2026-05-13):** This annex preserves the original
> operator User Guide as written before the 2026-05-07 `ao-`-prefix
> purge. Commands appear in their pre-purge form (`ao-ai-discover`,
> `ao-ai-migrate`, `ao-ai-db-migrate`, etc.); read those today as
> `aoctl dsc`, `aoctl mig`, etc. Workflow semantics are unchanged.

**AO Platform**

AO Platform — operator user guide

AOmation GmbH

April 2026

**AO Platform — operator user guide**

This guide walks through the \`aoai\` command-line interface

for the AO Platform from an operator's perspective. It

covers the four primary workflows the platform supports:

1\. **Backup and restore** (fs, db, vm, k8s)

2\. **Replication** (continuous source → target)

3\. **Migration** (discover → assess → migrate, with cutover hooks)

4\. **Recovery** (disaster recovery with plans)

Every verb follows the kubectl/docker convention:

nested subcommands, \`--help\` at every level with worked

examples, and a global \`--elapsed\`/\`-e\` flag for

wall-clock timing.

**Installation and environment**

\`aoai\` is a single static binary. The sandbox build

targets Rust 1.78; production builds use the modern

toolchain pinned in \`Cargo.toml.modern\`. All commands

accept \`--staging \<path>\` to override the staging root,

or fall back to the \`AOAI_STAGING_ROOT\` environment

variable.

export AOAI_STAGING_ROOT=/mnt/aoai-staging aoai --help

**Global flags**

Every command supports these flags:

> • \`--staging \<path>\` — override the staging root for

this invocation

> • \`--events stdout\|none\` (on long-running commands)

stream lifecycle events to stdout as they happen

> • \`--mock\` (on commands that execute external tools) —

use the in-memory mock executor instead of dialling

out; useful for testing the CLI surface without a

real backend

**Workflow 1: Backup and restore**

**Filesystem backup**

aoai backup fs \\ --source /srv/data \\ --staging /mnt/aoai-staging \\
--retention-days 30

**Database backup**

aoai backup db \\ --dsn oracle://scott@orahost/ORCL \\ --staging
/mnt/aoai-staging \\ --retention-days 90 \\ --events stdout

Database backup delegates to native tools per vendor:

Oracle uses RMAN/expdp, PostgreSQL uses pg_basebackup or

pg_dump, MongoDB uses mongodump, IBM Db2 uses BACKUP

DATABASE or db2move. The platform does not reimplement

these — it orchestrates them and captures their output.

**Virtual machine backup**

aoai backup vm \\ --vm-ref kubevirt://admin@api/prod/webapp-vm \\
--staging /mnt/aoai-staging \\ --events stdout

The \`vm_ref\` format is
\`\<scheme>://\<user>@\<host>/\<namespace>/\<vm-name>\`.

KubeVirt is the only driver wired up today. Future

drivers (VMware VADP, Nutanix AHV, Proxmox, libvirt,

Hyper-V) will be selected automatically based on the

scheme. Note that AIX LPARs are explicitly **out of scope**

for this verb because they are bare-metal-managed, not

hypervisor-managed, and belong in a separate partition

backup crate.

**Kubernetes cluster backup**

aoai backup k8s \\ --k8s-ref k8s://prod-cluster/production \\ --staging
/mnt/aoai-staging \\ --events stdout

The \`k8s_ref\` syntax is \`k8s://\<context>/\<namespace>\` for

namespace-scoped backups or \`k8s://\<context>/@cluster\` for

cluster-wide resources. The backup captures manifests for

all resource kinds (deployments, services, configmaps,

PVCs, etc.) via \`kubectl get -o yaml\`, records a PVC

index for downstream volume-snapshot integration, and

writes a cluster-info.json describing the source cluster

at backup time.

**Restore from backup**

Every backup verb has a symmetric restore:

# Filesystem restore aoai restore fs --set-id \<set> --target
/srv/data-restored # Database restore aoai restore db --set-id \<set>
--target-dsn postgres://... # VM restore — three identity modes aoai
restore vm \\ --set-id vm-kubevirt-webapp-vm-prod \\ --identity preserve
# same name as source (DR) # --identity new --target-name
webapp-vm-staging # --identity rename --target-name webapp-vm-v2 # K8s
restore with namespace rewrite aoai restore k8s \\ --set-id
k8s-prod-production \\ --target-context dr-cluster \\ --identity new
--target-namespace staging

K8s restore applies manifests in tier order

(namespaces → CRDs → RBAC → config → storage → services

→ workloads → network) to avoid circular dependencies.

Dry-run is supported via \`--dry-run\`.

**Archiving a VM backup set**

VM backup sets produced by \`aoai backup vm\` are written

to the staging root as directories with a standard

layout (\`backup.json\`, \`config/\`, \`disks/\`, \`metadata/\`).

To promote a VM backup to a long-retention,

OAIS-sealed compliance archive, feed the backup set

directory to the existing \`aoai archive fs\` pipeline —

the archive verb is directory-agnostic and does not

require a VM-specific variant.

# 1. Take a backup as usual aoai backup vm \\ --vm-ref
vmware://admin@vcenter.prod/dc1/webapp-vm \\ --staging /mnt/aoai-staging
# 2. Archive the backup set directory aoai archive fs
/mnt/aoai-staging/vm-vmware-webapp-vm-\<timestamp> \\ --signer-id
mock-signer \\ --algorithm mock-reverse \\ --storage /mnt/aoai-storage
\\ --retention-years 7 # 3. Verify the sealed archive any time later
aoai archive verify --storage /mnt/aoai-storage \\ --algorithm
mock-reverse \\ archives/set-\<timestamp>

The archive captures the full VM backup set contents

(VM config, disk images, metadata) as payload inside a

content-addressed, Merkle-tree-verified, OAIS-sealed

container. Chain integrity, index integrity, and seal

integrity are all verifiable via \`archive verify\`.

The same pattern works for KubeVirt, Libvirt, Proxmox,

and VMware backup sets without modification — the

archive pipeline only sees bytes and directories.

**Workflow 2: Replication**

Continuous source → target replication for disaster

recovery or zero-downtime migration preparation.

# Create a replication pipeline aoai replicate create \\ --pipeline-id
web-repl \\ --source kubevirt://admin@prod/webapp-vm \\ --target
kubevirt://admin@dr/webapp-vm \\ --schedule "every 15 minutes" # Start
the pipeline aoai replicate start --pipeline-id web-repl --events stdout
# Run one cycle manually (useful for testing) aoai replicate run-once
--pipeline-id web-repl --mock # Check status aoai replicate status
--pipeline-id web-repl # Pause, resume, stop aoai replicate pause
--pipeline-id web-repl aoai replicate resume --pipeline-id web-repl aoai
replicate stop --pipeline-id web-repl

Every pipeline emits \`cycle_started\`, \`cycle_completed\`,

and \`cycle_failed\` lifecycle events plus health metrics

for bytes replicated per cycle.

**Workflow 3: Migration — the full arc**

This is the workflow the current platform release focuses

on. It combines discovery, assessment, and migration into

a coherent operator flow.

**Step 1: Discover the source PL/SQL surface**

Query the Oracle data dictionary and produce a

normalized JSON describing every PL/SQL-bearing object:

aoai discover db oracle \\ --dsn oracle://scott@orahost:1521/ORCL \\
--schemas HR,FINANCE \\ --output /tmp/surface.json

Omit \`--schemas\` to discover all non-system schemas

automatically. The output JSON is documented in

\`docs/plsql-assess-input-schema.md\` and can also be

hand-written or produced by \`ora2pg\`, AWS SCT, or custom

scripts.

**Step 2: Assess the surface**

aoai assess db plsql \\ --input /tmp/surface.json \\ --output
/tmp/report.md \\ --format markdown \\ --edb-cost-estimate 25000

The assessment tool classifies every object as Green,

Yellow, or Red based on PL/SQL portability:

> • Green: portable to standard PostgreSQL with

minimal rewriting

> • Yellow: mechanical rewrites needed (NVL→COALESCE,

SYSDATE→CURRENT_TIMESTAMP, etc.)

> • Red: substantial rewrite required

(AUTONOMOUS_TRANSACTION, DBMS_SCHEDULER, CONNECT BY,

UTL_FILE, etc.) OR migration to EnterpriseDB

The assessment produces a **recommendation**:

> • Standard PostgreSQL when red \< 5% and yellow \< 20%
>
> • EnterpriseDB Postgres Advanced Server when red

\> 20% or yellow \> 50% — EDB's Oracle compatibility

layer handles many of the Red patterns without

rewriting

> • Operator decision required in the middle range —

cost/benefit depends on budget, in-house PL/SQL

expertise, and risk tolerance

The report is markdown by default (operators can hand it

to a migration planning meeting) or JSON for downstream

tooling.

**Step 3: Open the migration job**

Based on the assessment recommendation, pick a route by

choosing the target DSN scheme:

# Standard PostgreSQL target aoai migrate db open --job-id prod-mig \\
--source-dsn oracle://scott@prod/ORCL \\ --target-dsn
postgres://mig@pghost/targetdb \\ --schemas HR,FINANCE # OR:
EnterpriseDB target (uses same pipeline, # operator signals intent via
scheme) aoai migrate db open --job-id prod-mig \\ --source-dsn
oracle://scott@prod/ORCL \\ --target-dsn edb://mig@edbhost/targetdb \\
--schemas HR,FINANCE

EDB schemes supported: \`edb://\`, \`edbpostgres://\`,

\`enterprisedb://\`.

**Optional: configure cutover command hooks.** The

Model B cutover ceremony runs 7 steps including freeze,

role swap, and archive. Each of these accepts an

operator-supplied shell command run through the

executor:

aoai migrate db open --job-id prod-mig \\ --source-dsn
oracle://scott@prod/ORCL \\ --target-dsn edb://mig@edbhost/targetdb \\
--schemas HR,FINANCE \\ --freeze-command "sqlplus -s / @freeze.sql" \\
--role-swap-command "kubectl set env deploy/app
DB_URL=edb://mig@edbhost/targetdb" \\ --archive-command "sqlplus -s /
@readonly.sql"

The freeze command runs at step 2 of the ceremony, after

pre-verify and before the final data delta. Typical

implementations set source tablespaces to read-only, lock

the application user, or scale the source-facing

application to zero replicas. If not configured, the

ceremony emits \`cutover_freeze_skipped\` and the operator

is responsible for external freeze discipline.

The role swap command runs at step 5, after post-verify.

Typical implementations update the application's DNS or

environment to point at the new target. If not

configured, emits \`cutover_role_swap_skipped\`.

The archive command runs at step 6, after role swap.

Typical implementations lock the source database in

read-only mode so stale reads can't occur during the

grace period. If not configured, emits

\`cutover_archive_source_skipped\`.

**Step 4: Run initial sync**

aoai migrate db sync --job-id prod-mig --events stdout

This runs the initial expdp → psql COPY bulk load, which

can take hours for a large database. The \`--events stdout\`

flag streams \`sync_started\`, \`sync_table_started\`,

\`sync_table_completed\`, \`sync_completed\` events so

operators can watch progress.

**Step 5: Run incremental syncs as needed**

The sync verb is idempotent and dispatches on current

state. After the initial bulk load, subsequent calls

capture incremental deltas based on Oracle's SCN:

# Later: catch up with new changes aoai migrate db sync --job-id
prod-mig --events stdout

Each incremental sync produces a \`Shipping(n)\` state

round. Operators should run these until the delta is

small enough for the freeze window.

**Step 6: Verify**

aoai migrate db verify --job-id prod-mig --events stdout

Verify runs row-count queries on both sides for each

table and reports \`InSync\`, \`OutOfSync\`, or \`Drift\` per

table. Operators should see \`InSync\` on every table

before cutover.

**Step 7: Cut over**

aoai migrate db cutover --job-id prod-mig --events stdout

The 7-step ceremony runs:

1\. **Pre-verify** — row counts must match

2\. **Freeze** — runs freeze_command hook

3\. **Final delta** — last expdp + psql apply

4\. **Post-verify** — row counts must still match

5\. **Role swap** — runs role_swap_command hook

6\. **Archive source** — runs archive_command hook

7\. **Write manifest** — records the cutover audit trail

Each step emits \`cutover\_\<step>\_started\` and

\`cutover\_\<step>\_completed\` events. On failure, the

ceremony aborts with \`cutover_failed\` carrying the step

name, and the job state remains at the previous phase so

the operator can diagnose and retry.

**Workflow 4: Recovery**

Disaster recovery uses YAML plans that describe the

desired state and the orchestration steps to restore it:

# List available DR plans aoai recover list # Run a plan (dry-run
first!) aoai recover run --plan-id full-stack --dry-run aoai recover run
--plan-id full-stack --events stdout # Check in-progress recoveries aoai
recover status --run-id \<run>

Example plans ship in \`docs/recovery-plan-\*.yaml\`.

**Observability**

Every long-running verb supports \`--events stdout\` to

stream lifecycle events:

\[ts\] ao-ai-db-migrate lifecycle:cutover_started job=e1 \\
\[route=OracleToEdbPostgres tables_migrated=3\] \[ts\] ao-ai-db-migrate
lifecycle:cutover_freeze_started job=e1 \[ts\] ao-ai-db-migrate
lifecycle:cutover_freeze_completed job=e1 ... \[ts\] ao-ai-db-migrate
health: bytes_shipped_per_phase=14321 job=e1

Two event types:

> • Lifecycle events — \`\*\_started\`, \`\*\_completed\`,

\`\*\_failed\`, \`\*\_skipped\` — describe state transitions

and carry contextual fields (job id, route, driver,

error reason, etc.)

> • Health events — numeric metrics for capacity

planning, per-cycle totals, etc.

Events are consumed by the platform's observability

layer for dashboards, alerting, and compliance audit.

Operators can also pipe stdout to \`jq\` for ad-hoc

filtering.

**Troubleshooting**

**"PhaseNotImplemented" error during sync**

Some migration routes (Db2ToPostgres, MongoToPostgres,

OracleToOracle, PostgresToPostgres, MongoToMongo,

Db2ToDb2) are recognized by the scheme parser but have

no phase implementation yet. The error names the route

explicitly. Only \`OracleToPostgres\` and

\`OracleToEdbPostgres\` have full phase support at this

release.

**Mock mode shows "empty response queue" warnings**

The mock executor queues a fixed number of success

responses per phase. Cutover is the most sensitive verb

because it runs 7 steps with variable numbers of

commands. Make sure the job's table count and hook

configuration match what the mock was built for.

**Events don't appear with \`--events stdout\`**

Confirm the flag value is exactly \`stdout\` (not \`yes\`,

\`true\`, etc.). The default is \`none\`, which builds a

\`NoopSink\`. Only the exact string \`stdout\` selects

\`StdoutLineSink\`.

**Hook command fails at cutover**

When a configured hook exits non-zero, the ceremony

aborts with \`cutover_failed\` carrying \`step=\<hook_name>\`.

The job state remains at the step that failed, so the

operator can fix the hook and rerun cutover. The

ceremony is idempotent from the last successful step.

**What's next**

> • More migration routes: Db2ToPostgres, MongoToPostgres

have stub implementations. Full phase support is

tracked as follow-up work.

> • VM drivers: KubeVirt, Libvirt, Proxmox, and VMware

(via govc) all ship today. The govc-based VMware driver

is MVP-grade — fine for dev/test and small fleets, not

a Veeam replacement for enterprise production. A native

VDDK driver for enterprise VMware backup is designed in

\`docs/vmware-vddk-native-driver.md\` but not yet

implemented — it requires VDDK tarball access and a

real vSphere test environment. Nutanix AHV and Hyper-V

drivers are future work.

> • More assess crates: SQL Server T-SQL assessment,

Db2 routine assessment.

> • CLI discover verbs: \`aoai discover fs \<path>\` now performs

a basic synchronous filesystem walk (files, directories,

symlinks, total bytes). \`aoai discover cloud\`, \`discover

fabric\`, and \`discover network\` are wired as status verbs

that print their planned scope; the full implementations

are tracked as follow-up work.

See the \`ao-platform-cli-design.md\` document for the

long-term roadmap.
