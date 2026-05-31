# Phase 5.3b — Airflow REST + Auth Design

**Status:** 5.3b.0 design pass. Captures REST surface, auth, retry/breaker,
schema-version detection, and Kerberos approach for downstream sub-arcs.

## Scope reminder

Confirmed for the overall 5.3b program:

- **Driver order:** airflow first, then controlm, then the rest. The airflow
  pattern de-risks the others.
- **5.3b.0 (this arc):** Design pass + start of `ReqwestRunner` extraction
  (5.3b.1a) + start of airflow real driver (5.3b.1b).
- **Eventual airflow scope:** Tier 4 — production-grade with pagination,
  retry, schema-version detection across Airflow 2.x (v1 API) and 3.x
  (v2 API).
- **Auth:** Basic + Bearer + Kerberos/SPNEGO. Kerberos uses `cross-krb5`.
- **HTTP runner:** Extract `ReqwestRunner` from `discover-storage` into
  shared `ao-http-runner-reqwest` crate so both ONTAP and airflow consume
  the same one. Other future drivers (controlm, automic, iwa, hcl,
  stonebranch) do likewise.

## Airflow REST surface — version split

Airflow's REST API exists in two major versions in production deployments:

| Version | Airflow versions | Path prefix | Stack |
|---------|-----------------|-------------|-------|
| v1      | 2.0 – 2.x       | `/api/v1/`  | Connexion + Marshmallow (legacy) |
| v2      | 3.0+            | `/api/v2/`  | FastAPI (modern) |

Airflow 3.0 went GA in April 2025. Airflow 2.x is still on extended support
through 2026. **Production deployments span both — schema detection is
mandatory.** Airflow 3 also restructured authentication: custom backends now
go through `get_user_from_token()` rather than v1's `requires_authentication`
decorator.

### Schema-version detection strategy

On first contact with an unknown Airflow instance, the discoverer probes:

1. `GET /api/v2/version` → if 200, treat as Airflow 3.x (v2 API).
2. Else `GET /api/v1/version` → if 200, treat as Airflow 2.x (v1 API).
3. Else surface a clear error (not Airflow, or Airflow before 2.0, or
   API disabled).

The detected version is cached on the `AirflowDiscoverer` for the lifetime
of one `discover()` call. Per-call probing is acceptable; per-request would
be wasteful and burn rate budget on the version endpoint.

The result is a `SchemaVersion::V1` or `SchemaVersion::V2` enum value that
drives downstream URL construction and response parsing.

## Endpoint catalog (target for 5.3b.1c–d)

The mapping from Airflow concept → AO asset is fixed (per `WorkflowMeta`
taxonomy in `ao-asset`); the REST endpoints differ by API version.

| AO asset | v1 endpoint | v2 endpoint | Notes |
|----------|-------------|-------------|-------|
| `Workflow(Definition)` | `GET /api/v1/dags` | `GET /api/v2/dags` | Paginated. List of DAGs. |
| `Workflow(Definition)` detail | `GET /api/v1/dags/{dag_id}` | `GET /api/v2/dags/{dag_id}` | Per-DAG metadata. |
| `Workflow(Task)` | `GET /api/v1/dags/{dag_id}/tasks` | `GET /api/v2/dags/{dag_id}/tasks` | Tasks within a DAG. Read from DAG details on v2 (it embeds tasks). |
| `Workflow(Run)` | `GET /api/v1/dags/{dag_id}/dagRuns` | `GET /api/v2/dags/{dag_id}/dagRuns` | Paginated. Many per DAG. Discoverer caps to recent N. |
| `Workflow(Connection)` | `GET /api/v1/connections` | `GET /api/v2/connections` | Paginated. Discoverer scrubs sensitive fields (passwords, extras with credentials). |

### Pagination

Both API versions use `limit` + `offset` query parameters and return
`{ "total_entries": N, ... }` in the response body. Default `limit` is 100;
maximum is 100 (v1) / 1000 (v2). The discoverer implements pagination by
requesting `limit=100` (the safe maximum) and incrementing `offset` until
returned `total_entries` is reached.

### Retry policy

Reuses the storage runner's existing retry policy (RETRY_BACKOFF_CAPS_MS =
[200, 400, 800] ms with full jitter; 4 attempts initial + 3 retries).
Status-code mapping:

- 2xx → success
- 401 / 403 → `AirflowError::Auth`, no retry, breaker hit
- 429 → transient; retry with backoff
- 5xx → transient; retry with backoff
- Other 4xx (404, 422, etc.) → terminal; no retry, no breaker hit
  (these indicate caller error, not server-side issues)

### Pagination interaction with retry

If a paginated walk hits a transient failure on page N>1, the implementation
retries that page only, not the whole walk. Each `GET /api/v2/dags?offset=N&limit=100`
is independent.

## Auth design

### Common shape

`AirflowAuth` enum already defined in 5.3a skeleton:

```rust
pub enum AirflowAuth {
    Basic { user: String, password: String },
    Bearer { token: String },
    Kerberos { service_principal: String },
}
```

Each becomes an `AuthHeaders` strategy that the airflow driver invokes per
request to construct headers. The trait shape (proposed):

```rust
trait AuthHeaders {
    fn apply(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder;
}
```

Per-variant impls: Basic uses `.basic_auth(user, Some(password))`; Bearer
sets `Authorization: Bearer <token>`; Kerberos invokes the SPNEGO state
machine (see below).

### Kerberos / SPNEGO

**Crate choice:** `cross-krb5` (cross-platform: Linux + Windows + macOS;
modern async-friendly API; MIT/Apache; in active development).

**SPNEGO over HTTP — flow:**

1. Send request with no auth.
2. Server replies 401 with `WWW-Authenticate: Negotiate` header.
3. Client invokes GSSAPI to obtain initial token for service principal
   (`HTTP/airflow.example.com@REALM`).
4. Send request with `Authorization: Negotiate <base64(token)>`.
5. Server may reply with mutual-auth response token in `WWW-Authenticate`;
   client validates (optional but recommended).
6. On success, the Negotiate header is sticky for the connection — send
   it directly on subsequent requests (skip the 401 round-trip).

**Per-driver rather than per-runner:** SPNEGO state lives in the driver, not
the runner, because credential lifetime is per-host (one Airflow instance =
one principal). The runner stays generic.

**Test strategy for Kerberos:**

- Unit tests: mock the GSSAPI calls behind a trait. Validate the SPNEGO
  state machine (401 → produce token → 200 → reuse token). Tests do not
  exercise actual Kerberos crypto.
- Integration tests: skipped in CI by default; run only with `KRB5_REALM`
  env var set against a real KDC. Document setup with MIT Kerberos in a
  Linux VM.

**Sandbox limitation:** building `cross-krb5` requires `libkrb5-dev` on
Linux. The Claude Code sandbox does not have it installed and the network
allowlist may not permit installing it. Kerberos work will be code-reviewed
in the sandbox but actual builds happen on the user's dev machine.

## ReqwestRunner extraction (5.3b.1a)

The current `discover-storage::reqwest_runner::ReqwestRunner` (~640 lines)
needs to move into a new shared crate `ao-http-runner-reqwest`. What's in it:

- `ReqwestRunner` struct holding: `reqwest::Client`, base URL, breaker,
  recorder, creds reference, TLS pin verifier.
- `impl HttpRunner for ReqwestRunner` with retry + breaker + status
  classification (now returning `Result<HttpResponse, HttpError>` after
  Phase 5.3a).
- `Outcome` enum and `classify` function.
- `LastTransient` enum.
- TLS pinning support.

What it depends on internally that has to come too or be left behind:

- `crate::breaker::{CircuitBreaker, BreakerConfig, Admission}` — generic;
  comes too.
- `crate::creds::{Credentials, resolve}` — currently storage-specific
  (assumes `keyring` or env-var creds-ref scheme); leave behind in storage,
  pass `Credentials` in via constructor.
- `crate::tls_pin::PinnedVerifier` — generic; comes too.
- `ao_observability_metrics::HttpStatus` etc — generic; stays as dep.
- `OntapError` — STAYS in storage; runner's constructors take a generic
  error type or expose configuration constructors that map errors at the
  caller side. Decision: runner constructors return `Result<Self, ConfigError>`
  where `ConfigError` is local to `ao-http-runner-reqwest` and
  `discover-storage` maps to `OntapError` at its boundary.

**The extraction is a substantial mechanical refactor.** Expected size:

- Move 5 files (`reqwest_runner.rs`, `breaker.rs`, `tls_pin.rs`, plus
  Cargo.toml + lib.rs additions).
- Decouple storage-specific bits (the `creds_ref`-and-keyring path).
- Update `discover-storage` to consume the extracted version.
- Move tests.
- Run all 8 gates.

Honest estimate: this is its own arc (5.3b.1a) properly. Starting it in
this session is feasible; finishing in this session is not.

## Pacing decision — final status

All sub-arcs through 5.3b.1d complete. Status:

- **5.3b.0** (design doc) — ✅ done
- **5.3b.1a-minimal** — ✅ `MinimalReqwestRunner` scaffold (3 tests)
- **5.3b.1b** — ✅ `list_dags_v2` proof-of-life (5 tests)
- **5.3b.1c** — ✅ pagination + Basic/Bearer auth + DAG details + asset emission (25 tests)
- **5.3b.1c-cont** — ✅ tasks + runs + connections endpoints + full emit (34 tests)
- **5.3b.1d** — ✅ orchestrator + schema-version detection + `dsc_lib_core_graph` (40 tests)
- **5.3b.1a-full** — ✅ production `ReqwestRunner` extracted from `discover-storage`
  into `ao-http-runner-reqwest`. Auth decoupled via D3 (`AuthHeaders` trait in
  `ao-http-runner` foundation). Storage migrated to wrapped stack
  (`AuthenticatedRunner<ReqwestRunner>` + `KeyringCredsAuth`). Legacy
  `reqwest_runner.rs` deleted from storage. `MinimalReqwestRunner` retained
  for quick testing scenarios.

### Production usage recommendation (post-extraction)

```rust
// Production:
let runner = ao_http_runner_reqwest::ReqwestRunner::new(host, tls_pin)?;
let auth = ao_http_runner::auth::AuthenticatedRunner::new(
    runner,
    Box::new(ao_http_runner::auth::BasicAuthHeaders::new(user, pass)),
);
let discoverer = AirflowDiscoverer::new(config, Arc::new(auth));
let graph = discoverer.dsc_lib_core_graph(&DiscoveryLimits::default()).await?;
```

### Remaining arcs

- **5.3b.1e** (deferred) — v1 endpoint routing for Airflow 2.x.
- **5.3b.2** (deferred) — Kerberos/SPNEGO via cross-krb5.
- **5.3c onward** — second workflow driver (controlm or iwa).

