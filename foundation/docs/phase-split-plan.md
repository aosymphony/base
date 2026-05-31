**AO Platform**

AO Platform — Product Split Plan

AOmation GmbH

April 2026

**AO Platform — Product Split Plan**

**Five products + shared foundation**

|                    |                        |            |                                                |
|--------------------|------------------------|------------|------------------------------------------------|
| **Product**        | **Directory**          | **Crates** | **Competes with**                              |
| \*\*foundation\*\* | \`crates/foundation/\` | 10         | (shared infrastructure)                        |
| \*\*ao_dsc\*\*     | \`crates/dsc/\`        | 66         | BMC Helix Discovery, ServiceNow ITOM, Device42 |
| \*\*ao_pct\*\*     | \`crates/pct/\`        | 113        | Veeam, Rubrik, Cohesity, Commvault, Veritas    |
| \*\*ao_obs\*\*     | \`crates/obs/\`        | 6          | Datadog, Dynatrace, BMC Helix Ops, Grafana     |
| \*\*ao_mft\*\*     | \`crates/mft/\`        | 5          | IBM Sterling, Axway CFT, GoAnywhere, MOVEit    |

**Dependency graph**

foundation (10) ↗ ↑ ↑ ↖ dsc(66) pct(113) obs(6) mft(5) No cross-product
dependencies.

**Foundation crates**

|                              |                                                       |
|------------------------------|-------------------------------------------------------|
| **Crate**                    | **Purpose**                                           |
| \`ao-asset\`                 | Asset taxonomy, identity, relationships, store        |
| \`ao-cli-common\`            | CLI plumbing                                          |
| \`ao-http-runner\`           | HTTP transport trait + auth composition               |
| \`ao-http-runner-reqwest\`   | Production runner (retry, breaker, TLS-pin)           |
| \`ao-observability\`         | Event sink abstraction                                |
| \`ao-observability-metrics\` | Metrics SDK + Prometheus exporter                     |
| \`ao-aoctl\`                 | Top-level CLI dispatcher                              |
| \`ao-api-server\`            | Axum REST API framework                               |
| \`ao-crypto\`                | AES-256-GCM + ChaCha20-Poly1305 + envelope encryption |
| \`ao-compress\`              | zstd/lz4/gzip compression                             |

**MCP servers (future)**

|                |             |                                                    |
|----------------|-------------|----------------------------------------------------|
| **Server**     | **Product** | **Responsibility**                                 |
| \`ao-dsc-mcp\` | dsc         | Asset graph queries, CMDB push                     |
| \`ao-pct-mcp\` | pct         | Job management, policy CRUD, restore triggers      |
| \`ao-obs-mcp\` | obs         | Metrics queries, alert management                  |
| \`ao-mft-mcp\` | mft         | Transfer status, partner management, audit queries |

**Split execution**

The directory structure IS the split. No crate moves needed.

Foundation becomes a published dependency (private registry).

Each product gets its own workspace, Cargo.lock, CI pipeline.
