# AO Platform — Objstor — Architecture

*Consumers: `pct` sub-products (bkp cold-tier writes, rcv immutable-tier reads, arc long-term retention with Object Lock + lifecycle); `obs` log archival; `dsc` bucket inventory.*

## 1. Architectural role

objstor is a **read/write transport utility** for cloud object
stores. It sits between the abstraction-layer code (the `aip`
crate's `Storage` trait, the `pack` orchestrator's
`AppendSource` / `UploadSource` types) and the wire protocols of
S3-compatible buckets and Azure Blob containers.

The architectural goal: keep the wire-level details (Sig v4
signing, XML response parsing, multi-part chunking) out of the
products that consume cloud storage, so each product (`pct`,
`aip`, `obs`, `mig`, `dsc`) sees a single uniform API regardless
of cloud target.

## 2. Module layout

```
crates/foundation/objstor/
├── walker/
│   ├── s3/                   generic S3-compatible bucket walker
│   └── azure-blob/           Azure Blob container walker
└── uploader/
    ├── s3/                   generic S3-compatible bucket uploader
    └── azure-blob/           Azure Blob container uploader
```

There is no top-level `objstor` library crate — the four sibling
crates are direct workspace members and consumers depend on
whichever ones they need.

## 3. Walker contract

Both walker crates expose the same surface:

```rust
pub fn walk_bucket(
    config: &WalkerConfig,
) -> Result<Vec<AppendSource>, WalkerError>;
```

`AppendSource` is the same type the local-filesystem walker
produces — every consumer of `pack::orchestrate::pack_initial_to_set`
or `pack_append_to_set` works against this single shape regardless
of source.

**Per-walker config:**

| Field           | `foundation-objstor-walker-s3`    | `foundation-objstor-walker-azure-blob`          |
|-----------------|------------------------|--------------------------------------|
| Endpoint        | S3 endpoint URL        | `https://<account>.blob.core.windows.net` |
| Auth            | access-key + secret    | account-key (Shared Key)             |
| Bucket / container | bucket name         | container name                       |
| Prefix          | object-key prefix      | blob-name prefix                     |
| Region          | required (Sig v4 scope)| n/a                                  |
| Pagination      | `continuation-token`   | `marker`                             |

## 4. Uploader contract

```rust
pub fn upload_to_bucket(
    config: &UploaderConfig,
    sources: Vec<UploadSource>,
) -> Result<UploadOutcome, UploaderError>;
```

`UploadSource` carries the inverse of `AppendSource`: target key,
body bytes (or stream), per-blob metadata, content type, and
optional cache-control / content-encoding headers.

The uploader is the **inverse** of the walker — operators can
walk a bucket, modify in flight (re-encrypt, re-pack), and
upload back. Used by `mig` cloud-bucket replay (extract from
source bucket, push to target bucket) and by `pct` archive
emission (push packed AIP archives to a cloud destination).

## 5. Multi-part / block-blob handling

| Object size        | walker behaviour    | uploader behaviour              |
|--------------------|---------------------|----------------------------------|
| < 5 MB             | single GET          | single PUT                       |
| 5 MB – 5 GB        | range-GET if needed | multi-part upload (S3) / block blob put-block-list (Azure) |
| > 5 GB             | range-GET required  | multi-part / block-blob mandatory|

The threshold is a config knob (`--multipart-threshold`); defaults
follow the cloud's recommended values.

## 6. Auth: hand-rolled, dep-light

Both auth schemes are implemented inline rather than via the
vendor SDKs. Motivation: small dep tree, audit-friendly, no
hidden network calls.

**AWS Sig v4** (`foundation-objstor-walker-s3`, `foundation-objstor-uploader-s3`):
- Canonical request → string-to-sign → derived signing key →
  signature
- Headers: `x-amz-content-sha256`, `x-amz-date`, `Authorization`
- Single-shot or chunked-encoding (chunked used for large PUTs)

**Azure Shared Key** (`foundation-objstor-walker-azure-blob`, `foundation-objstor-uploader-azure-blob`):
- Canonicalised resource string + canonicalised headers
- HMAC-SHA256 over the string-to-sign with the storage account
  key
- Header: `Authorization: SharedKey <account>:<sig>`

**SAS-token support** (`foundation-objstor-uploader-azure-blob`):
- Operators can configure a pre-signed SAS URL instead of a
  Shared Key — useful for delegated-access scenarios where the
  AO platform doesn't hold the account key.

## 7. Concurrency model

Each walker / uploader is a synchronous library API
(`reqwest::blocking`). Concurrency is the caller's responsibility:

- `pct` archive emission spawns a worker thread per AIP segment
  upload.
- `mig` cloud-bucket replay uses a Rayon iterator over the
  `Vec<UploadSource>` returned by the walker.
- The auth code is `Send + Sync`; signing tokens are recomputed
  per request, so no shared mutable signing state.

## 8. Targets validated

| Endpoint                                         | `foundation-objstor-walker-s3` | `foundation-objstor-uploader-s3` | `foundation-objstor-walker-azure-blob` | `foundation-objstor-uploader-azure-blob` |
|--------------------------------------------------|---------------------|-----------------------|-----------------------------|-------------------------------|
| AWS S3                                           | ✓         | ✓           | n/a               | n/a                 |
| MinIO                                            | ✓         | ✓           | n/a               | n/a                 |
| SeaweedFS (S3 API)                               | ✓         | ✓           | n/a               | n/a                 |
| Pure FlashBlade S3                               | ✓         | ✓           | n/a               | n/a                 |
| Huawei OceanStor Pacific S3                      | ✓         | ✓           | n/a               | n/a                 |
| Wasabi                                           | ✓         | ✓           | n/a               | n/a                 |
| Backblaze B2 (S3-compatible)                     | ✓         | ✓           | n/a               | n/a                 |
| GCS S3-interop                                   | ✓         | ✓           | n/a               | n/a                 |
| Azure Storage Account                            | n/a       | n/a         | ✓                 | ✓                   |
| Azurite (local emulator)                         | n/a       | n/a         | ✓                 | ✓                   |

## 9. Persistence

objstor is a transport utility — it persists no platform state
of its own. Each invocation does HTTP + auth and returns an
in-memory `Vec`; the caller decides what to do with the result.

For storage backend trade-offs (when to pick S3 vs Azure Blob vs
SeaweedFS, latency / sovereignty / cost considerations) see
[`base-persistence.md`](../../foundation/docs/base-persistence.md)
§ 2.4 *Object stores*.

## 10. Cross-references

- objstor master + crate inventory: `objstor-master.md`
- AIP `Storage` trait that uses objstor for cloud backends:
  `crates/aip/docs/aip-architecture.md § Persistence`
- Pack / unpack APIs consuming `AppendSource` / `UploadSource`:
  `crates/aip/pack/`, `crates/aip/unpack/`
- Foundation persistence reference:
  `crates/foundation/docs/base-persistence.md`
