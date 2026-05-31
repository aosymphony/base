# Phase 5.3c — IWA (IBM Workload Automation) driver design

**Status:** Design pass for the second workflow-engine driver.
Validates the airflow pattern transfers to a different vendor.

## IWA product context

IBM Workload Automation (IWA) is the successor to Tivoli Workload
Scheduler (TWS). Current version: 10.2.x. HCL also sells a fork
(HCL Workload Automation) from the same codebase — the `ao-
discover-workflow-hcl` crate covers that variant in a later arc.

## REST API surface

IWA provides REST APIs since 9.3 FP2. Two versions:

| Version | IWA versions | Path prefix | Notes |
|---------|-------------|-------------|-------|
| V1      | 9.3 FP2+    | `/twsd/engine/` | Legacy; limited payloads |
| V2      | 10.2.0+     | `/twsd/plan/` + `/twsd/model/` | Modern; OQL filtering, improved payloads |

Default HTTPS port: 31116. Auth: HTTP Basic over TLS (user:password).

### Endpoint catalog

| AO asset | V2 endpoint | Notes |
|----------|-------------|-------|
| `Workflow(Definition)` | `GET /twsd/model/jobstreams` | Job stream definitions (model/database) |
| `Workflow(Task)` | `GET /twsd/model/jobstreams/{id}/jobs` | Jobs within a job stream definition |
| `Workflow(Run)` | `GET /twsd/plan/{planId}/jobstreams` | Job stream instances in the scheduling plan |
| `Workflow(Connection)` | `GET /twsd/model/variabletables` | Variable tables — IWA equivalent of shared config/credentials |

Extra discovery-relevant endpoints:
- `GET /twsd/plans` — list available plans (current, pre-production). Discoverer probes this first.
- `GET /twsd/model/workstations` — agents/servers where jobs run. Maps to `Compute` assets (deferred).

### Pagination

V2 uses `offset` + `limit` query params. Response envelope includes
`totalCount` (or `count` depending on endpoint). Default limit appears
to be 50; maximum TBD (needs live testing). Discoverer loops until
`totalCount` reached, same three-condition termination as airflow.

### Filtering

V2 supports two mechanisms:
- `planFilter` — conman-like syntax (IWA-specific query language)
- `oql` — simpler query syntax with ordering support

For discovery we'll use `oql` for its simplicity. Filtering is
optional — the discoverer can enumerate everything and filter
client-side for the initial implementation.

### Auth

Basic auth over HTTPS. No bearer token mode in the standard
product. Kerberos/SPNEGO is not natively supported by the IWA
REST endpoint — it's possible via an SSO front-end but that's
a deployment concern, not a protocol concern at the API level.

For this driver: `IwaAuth::Basic { user, password }` only.
The `Bearer` and `Kerberos` enum variants exist in the skeleton
for future extension but are not wired.

## Mapping to AO asset taxonomy

```
IWA concept          → AO WorkflowKind     → IdentityKey namespace
─────────────────────────────────────────────────────────────────
Job stream (model)   → Definition          → "iwa-jobstream"
Job (in stream)      → Task                → "iwa-job"
Job stream instance  → Run                 → "iwa-jobstream-instance"
Variable table       → Connection          → "iwa-variable-table"
```

Identity keys are instance-qualified: `{instance_url}|{object_id}`.

Relationships:
- Job `-[PartOf]->` JobStream (always)
- JobStreamInstance `-[Instantiates]->` JobStream (always)
- Job `-[UpstreamOf]->` Job (from dependency info in the model, if available)

## Plan for this arc

Same sub-arc structure as airflow, compressed because the pattern exists:

| Sub-arc | Scope |
|---------|-------|
| 5.3c.0  | This design doc |
| 5.3c.1  | Proof of life: `list_jobstreams()` + parse + mock tests |
| 5.3c.2  | Full driver: all 4 asset kinds + orchestrator + asset emission + relationships |

Target: ship 5.3c.0 + 5.3c.1 this arc; 5.3c.2 in the next.

## Differences from airflow to watch for

1. **Plan dimension.** IWA runs (job stream instances) live inside a
   plan, not in a global namespace. Discoverer must probe plans first.
2. **No schema-version detection probe.** IWA doesn't have an equivalent
   of Airflow's `/api/v2/version`. Version detection (if needed) would
   parse server response headers or probe a known V2-only endpoint.
3. **Variable tables ≠ Connections.** Airflow connections have
   host/port/schema fields. IWA variable tables are key-value
   pairs used for parameter substitution. The `Connection` asset
   kind is a loose mapping; the `additional_props` field will carry
   the IWA-specific shape.
4. **OQL filtering.** Airflow pagination is `limit+offset` only. IWA
   V2 adds a query language for server-side filtering. The initial
   driver won't use it (enumerate everything), but it's available
   for future optimization.
