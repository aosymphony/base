# AO Platform — Objstor — Master Reference

*Object-store walker + uploader utility — bridges S3-compatible
buckets and Azure Blob containers to the platform's pack /
unpack pipelines.*

*Consumers: `pct` sub-products — `bkp` cold-tier writes, `rcv` immutable-tier reads (compliance-mode Object Lock), `arc` long-term retention (Object Lock + lifecycle); `obs` log archival to object storage; `dsc` walks object-storage buckets to inventory contents.*

`crates/foundation/objstor/` is a **utility-tier** package (per the doc-template
taxonomy in `feedback_doc_template.md`). It provides minimal
fragment-level access to cloud object stores so that the
backup, restore, and migration workflows can read from / write
to S3-compatible buckets and Azure Blob containers without
each consuming product re-implementing the storage protocols.

## 1. Scope

objstor is a small, focused utility — four sibling crates split
into two roles:

```
crates/foundation/objstor/
├── walker/                        Read role — list-and-GET from object stores
│   ├── s3                         Generic S3-compatible (AWS S3, MinIO,
│   │                              FlashBlade, Pacific S3, Wasabi,
│   │                              Backblaze B2, GCS-interop, …)
│   └── azure-blob                 Azure Blob (real cloud + Azurite)
│
└── uploader/                      Write role — PUT to object stores
    ├── s3                         S3-compatible PUT (inverse of foundation-objstor-walker-s3)
    └── azure-blob                 Azure Blob PUT (inverse of foundation-objstor-walker-azure-blob)
```

Walkers produce `AppendSource` entries that hand directly to
`pack::orchestrate::pack_initial_to_set` /
`pack_append_to_set` — the same shape that the local-filesystem
walker (`LocalFsBackupDriver::walk_filesystem`) produces.
Uploaders consume the inverse `UploadSource` shape — used
to close the cloud-bucket replay round trip.

## 2. Crate inventory

| Crate                  | Role     | Auth                                          | Targets                                                                |
|------------------------|----------|-----------------------------------------------|------------------------------------------------------------------------|
| `foundation-objstor-walker-s3`            | Walker   | AWS Sig v4 (`AWS4-HMAC-SHA256`, hand-rolled)  | AWS S3, FlashBlade S3, Pacific S3, MinIO, Wasabi, Backblaze B2, GCS-interop |
| `foundation-objstor-walker-azure-blob`    | Walker   | Azure Shared Key (HMAC-SHA256, hand-rolled)   | Azure Storage Account containers, Azurite                              |
| `foundation-objstor-uploader-s3`          | Uploader | AWS Sig v4                                    | Same set as `foundation-objstor-walker-s3`                                        |
| `foundation-objstor-uploader-azure-blob`  | Uploader | Azure Shared Key + SAS token support          | Same set as `foundation-objstor-walker-azure-blob`                                |

Auth is **hand-rolled** in both walkers and uploaders — no
`aws-sdk-s3` / `azure-sdk-rs` transitive dependency stack. The
motivation: keep the dep footprint small for the EU-sovereignty
build. Both auth schemes are simple enough to implement in a few
hundred lines (AWS Sig v4 spec is well-documented; Azure Shared
Key signing is a 50-line HMAC-over-canonicalised-headers).

## 3. Consumers

| Consumer                                        | Role     | Path                                            |
|-------------------------------------------------|----------|-------------------------------------------------|
| `pct` backup pipelines (cloud sources)          | Walker   | Walks an S3 bucket as a backup source           |
| `pct` archive emission (cloud destinations)     | Uploader | Uploads packed AIP archives to S3 / Azure Blob  |
| `aip` `Storage` trait — cloud backends          | Both     | `S3Storage` / `AzureBlobStorage` impls          |
| `obs` warm-raw / cold tiers                     | Both     | SeaweedFS via the S3-compatible API             |
| `mig` cloud-bucket replay                       | Both     | Inverse pair: walk source → upload to target    |
| `dsc` discovery via `discover-fs-object-*`      | Walker   | S3-bucket asset discovery                       |

## 4. Streaming + parallelism

Both walkers and uploaders support:

- **Streaming reads** via paginated list operations (S3
  ListObjectsV2 with continuation tokens; Azure with `marker`).
- **Parallel chunked transfer** for large objects (Multi-part
  upload on S3 side; Block-blob put-block + put-block-list on
  Azure side).
- **`reqwest::blocking`** as the HTTP client — sync API surface
  matches the rest of the workspace's archival paths (which are
  predominantly synchronous).

## 5. Sovereignty notes

- All four crates work against **self-hosted** S3-compatible
  endpoints (MinIO, SeaweedFS, Pure FlashBlade) and against
  Azurite (Microsoft's local Azure-Blob emulator). The same code
  path serves cloud-managed and self-hosted deployments.
- No phone-home, no telemetry, no third-party SDK with
  hidden network calls. Hand-rolled Sig v4 + Shared Key keep
  the audit story simple.

## 6. Cross-references

- Architecture: `objstor-architecture.md`
- AIP storage backends consuming objstor: `crates/aip/docs/aip-architecture.md § Persistence`
- Foundation persistence reference (when to pick S3 vs Azure
  vs SeaweedFS as the cloud backend): `crates/foundation/docs/base-persistence.md`
- Pack / unpack APIs that consume `AppendSource` /
  `UploadSource`: `crates/aip/pack/`, `crates/aip/unpack/`
