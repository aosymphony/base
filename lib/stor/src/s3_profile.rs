//! # WHICH S3 THIS IS — the profile
//!
//! THE HOME OF THE TABLE (2026-09-23): an S3 profile is a property of an
//! ENDPOINT, and `Endpoint` lives here, so this is where the profiles
//! belong — pack reads it for a source and a target alike, and ao-extr's
//! walker takes the same table. Until the next cohort cut ao-extr still
//! carries its own copy (it depends on this crate by a frozen tag, so a new
//! type here is not visible to it yet); at the cut its copy goes and it
//! re-exports this one. Keep the two in step until then.
//!
//! USER-RULED 2026-09-23: "one walker with many profiles, one profile for
//! rgw, minio, …". The S3 protocol is one — list, head, ranged get — and
//! that is why there is ONE walker. What differs between implementations
//! is capability and limit: how many keys a page may carry, whether the
//! region in the signature has to be the real one, how hard the endpoint
//! may be pushed, what a single-part ETag means, what a writer's smallest
//! multipart part may be. Those are DATA, not another walker.
//!
//! A profile is DECLARED (the operator names it) and conservative where
//! nothing is declared: `generic` asks for small pages, signs with the
//! region it is given, retries politely and trusts no ETag.
//!
//! Where an implementation differs in its VERB SEQUENCE rather than its
//! limits — Azure Blob's REST shape, a Centera CAS, NDMP, Swift — it is a
//! different access model and has a walker of its own. That line is the
//! fleet's existing taxonomy and this module does not move it.

use serde::{Deserialize, Serialize};

/// What a writer may do with parts, and a reader with pages and retries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct S3Profile {
    /// the profile's own name, as the operator declares it
    pub name: String,
    /// what the implementation is, for the run's record
    pub about: String,
    /// keys per listing page. AWS caps at 1000; a Ceph RGW with a sharded
    /// bucket index answers faster in smaller bites, and a gateway under an
    /// ILM policy (StorageGRID) likewise.
    pub max_keys: u32,
    /// path-style addressing (`/<bucket>/<key>`) rather than virtual-host.
    /// Only AWS and GCS want virtual-host by default.
    pub path_style: bool,
    /// whether the region in the Sig v4 scope must be the endpoint's real
    /// one. AWS and GCS are strict; RGW, MinIO and the array gateways sign
    /// with whatever they are given.
    pub strict_region: bool,
    /// whether a SINGLE-PART object's ETag is its md5 — the shortcut a
    /// reader may take instead of hashing the body. Multipart ETags are
    /// never an md5 anywhere; some gateways do not give one at all.
    pub etag_is_md5: bool,
    /// the smallest part a WRITER may use (bytes) and the most parts it may
    /// make. Declared here for the restore side; the walker only reads.
    pub multipart_floor: u64,
    pub max_parts: u32,
    /// whether ranged GET is answered (the seeking reader needs it)
    pub ranged_get: bool,
    /// requests per second this endpoint tolerates, where it says so
    /// (Wasabi and B2 publish ceilings; AWS and a local RGW do not).
    pub rate_limit_rps: Option<u32>,
    /// how a 429 or a 5xx is met: tries in total, and the first backoff
    pub retry_tries: u32,
    pub retry_backoff_ms: u64,
}

impl Default for S3Profile {
    fn default() -> Self {
        Self::generic()
    }
}

impl S3Profile {
    /// THE CONSERVATIVE ONE: what an unnamed endpoint gets. Small pages,
    /// the region as given, no ETag trusted, polite retries.
    pub fn generic() -> Self {
        Self {
            name: "generic".into(),
            about: "an S3-compatible endpoint that has not said which it is".into(),
            max_keys: 500,
            path_style: true,
            strict_region: false,
            etag_is_md5: false,
            multipart_floor: 8 * 1024 * 1024,
            max_parts: 10_000,
            ranged_get: true,
            rate_limit_rps: None,
            retry_tries: 4,
            retry_backoff_ms: 250,
        }
    }

    /// Every profile the walker knows, `generic` first.
    pub fn all() -> Vec<S3Profile> {
        PROFILES.iter().map(|d| Self::named(d.name)).collect()
    }

    /// The names an operator may declare.
    pub fn names() -> Vec<&'static str> {
        PROFILES.iter().map(|d| d.name).collect()
    }

    /// The profile a declared name or alias stands for — `None` for a name
    /// no profile answers to (which [`S3Profile::named`] takes as `generic`).
    pub fn canonical(name: &str) -> Option<&'static str> {
        let n = name.trim().to_ascii_lowercase();
        PROFILES.iter().find(|d| d.name == n || d.aliases.contains(&n.as_str())).map(|d| d.name)
    }

    /// Resolve a declared name. An unknown name is NOT an error — it is
    /// the conservative profile, and the run says so.
    pub fn named(name: &str) -> Self {
        let g = Self::generic();
        match Self::canonical(name).unwrap_or("generic") {
            "aws" => Self {
                name: "aws".into(),
                about: "AWS S3".into(),
                max_keys: 1000,
                path_style: false,
                strict_region: true,
                etag_is_md5: true,
                multipart_floor: 5 * 1024 * 1024,
                ..g
            },
            // CEPH RADOS GATEWAY (user-asked 2026-09-23): RADOS underneath,
            // S3 on the wire. The bucket index is sharded, so a smaller page
            // is answered faster and more evenly; the region in the
            // signature is ignored; a single-part ETag is the body's md5.
            "rgw" => Self {
                name: "rgw".into(),
                about: "Ceph RADOS Gateway — the S3 gateway of a Ceph cluster".into(),
                max_keys: 500,
                path_style: true,
                strict_region: false,
                etag_is_md5: true,
                multipart_floor: 5 * 1024 * 1024,
                ..g
            },
            "minio" => Self {
                name: "minio".into(),
                about: "MinIO".into(),
                max_keys: 1000,
                path_style: true,
                strict_region: false,
                etag_is_md5: true,
                multipart_floor: 5 * 1024 * 1024,
                ..g
            },
            "storagegrid" => Self {
                name: "storagegrid".into(),
                about: "NetApp StorageGRID — an ILM policy stands behind the bucket".into(),
                max_keys: 500,
                path_style: true,
                strict_region: false,
                etag_is_md5: true,
                multipart_floor: 5 * 1024 * 1024,
                retry_tries: 5,
                retry_backoff_ms: 400,
                ..g
            },
            "flashblade" => Self {
                name: "flashblade".into(),
                about: "Pure Storage FlashBlade S3".into(),
                max_keys: 1000,
                path_style: true,
                strict_region: false,
                etag_is_md5: true,
                multipart_floor: 5 * 1024 * 1024,
                ..g
            },
            "pacific" => Self {
                name: "pacific".into(),
                about: "Huawei OceanStor Pacific S3".into(),
                max_keys: 1000,
                path_style: true,
                strict_region: false,
                etag_is_md5: true,
                multipart_floor: 5 * 1024 * 1024,
                ..g
            },
            "wasabi" => Self {
                name: "wasabi".into(),
                about: "Wasabi — a published request ceiling".into(),
                max_keys: 1000,
                path_style: true,
                strict_region: true,
                etag_is_md5: true,
                multipart_floor: 5 * 1024 * 1024,
                rate_limit_rps: Some(100),
                retry_tries: 6,
                retry_backoff_ms: 500,
                ..g
            },
            "b2" => Self {
                name: "b2".into(),
                about: "Backblaze B2 through its S3-compatible API".into(),
                max_keys: 1000,
                path_style: true,
                strict_region: true,
                // B2's S3 API gives an md5 ETag for single-part uploads it
                // received as a single part; large-file uploads do not.
                etag_is_md5: false,
                multipart_floor: 5 * 1024 * 1024,
                rate_limit_rps: Some(50),
                retry_tries: 6,
                retry_backoff_ms: 500,
                ..g
            },
            "gcs" => Self {
                name: "gcs".into(),
                about: "Google Cloud Storage through its S3 interoperability API".into(),
                max_keys: 1000,
                path_style: true,
                strict_region: false,
                etag_is_md5: true,
                multipart_floor: 5 * 1024 * 1024,
                ..g
            },
            _ => g,
        }
    }
}

/// ONE PROFILE'S IDENTITY: the name an operator declares, the aliases it
/// answers to as well, and the vendor and product it stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfileDef {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub vendor: &'static str,
    pub product: &'static str,
}

/// THE PROFILES — the one list (user-asked 2026-11-08: "show also the s3
/// gateway with the different profiles as providers"): every name, alias,
/// vendor and product, `generic` first. [`S3Profile::named`] resolves its
/// aliases here, [`profile_list`] lists it with each profile's limits, and
/// `aoex pkmg s3 profiles` and the GUI's Providers ▸ S3 gateway show it.
pub const PROFILES: &[ProfileDef] = &[
    ProfileDef { name: "generic", aliases: &[], vendor: "any", product: "an S3-compatible endpoint that has not said which it is" },
    ProfileDef { name: "aws", aliases: &["s3", "amazon"], vendor: "Amazon Web Services", product: "Amazon S3" },
    ProfileDef { name: "rgw", aliases: &["ceph", "ceph-rgw", "rados"], vendor: "Ceph (IBM / Red Hat, the Ceph Foundation)", product: "Ceph RADOS Gateway" },
    ProfileDef { name: "minio", aliases: &[], vendor: "MinIO", product: "MinIO Object Storage" },
    ProfileDef { name: "storagegrid", aliases: &["netapp-storagegrid"], vendor: "NetApp", product: "StorageGRID" },
    ProfileDef { name: "flashblade", aliases: &["purefb", "pure-flashblade"], vendor: "Pure Storage", product: "FlashBlade S3" },
    ProfileDef { name: "pacific", aliases: &["huawei-pacific", "oceanstor-pacific"], vendor: "Huawei", product: "OceanStor Pacific S3" },
    ProfileDef { name: "wasabi", aliases: &[], vendor: "Wasabi Technologies", product: "Wasabi Hot Cloud Storage" },
    ProfileDef { name: "b2", aliases: &["backblaze", "backblaze-b2"], vendor: "Backblaze", product: "B2 Cloud Storage (S3-compatible API)" },
    ProfileDef { name: "gcs", aliases: &["google"], vendor: "Google Cloud", product: "Cloud Storage (S3 interoperability API)" },
];

/// One row of [`profile_list`]: a profile's identity and its limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileEntry {
    pub name: String,
    pub aliases: Vec<String>,
    pub vendor: String,
    pub product: String,
    /// the limits and trust flags: page size (`max_keys`), multipart floor
    /// and parts, retries, rate limit, addressing, region, ETag, ranged GET
    pub profile: S3Profile,
}

/// EVERY PROFILE WITH ITS LIMITS, in the list's order (`generic` first) —
/// the single source the S3 gateway's provider rows are made from.
pub fn profile_list() -> Vec<ProfileEntry> {
    PROFILES
        .iter()
        .map(|d| ProfileEntry {
            name: d.name.to_string(),
            aliases: d.aliases.iter().map(|a| a.to_string()).collect(),
            vendor: d.vendor.to_string(),
            product: d.product.to_string(),
            profile: S3Profile::named(d.name),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_name_is_the_conservative_profile() {
        let p = S3Profile::named("something-nobody-ships");
        assert_eq!(p.name, "generic");
        assert_eq!(p.max_keys, 500);
        assert!(!p.etag_is_md5, "nothing is trusted about an unknown endpoint");
    }

    #[test]
    fn rgw_answers_to_its_aliases() {
        for n in ["rgw", "ceph", "ceph-rgw", "RADOS", " rgw "] {
            assert_eq!(S3Profile::named(n).name, "rgw", "{n}");
        }
        let rgw = S3Profile::named("rgw");
        assert!(rgw.path_style, "a gateway is reached path-style");
        assert!(!rgw.strict_region, "the signature's region is ignored");
        assert_eq!(rgw.max_keys, 500, "the bucket index is sharded");
    }

    #[test]
    fn aws_is_the_one_that_is_strict() {
        let aws = S3Profile::named("aws");
        assert!(aws.strict_region);
        assert!(!aws.path_style, "virtual-host addressing");
        assert_eq!(aws.max_keys, 1000, "the protocol's own ceiling");
    }

    #[test]
    fn every_name_resolves_to_itself() {
        for n in S3Profile::names() {
            assert_eq!(S3Profile::named(n).name, n, "{n}");
        }
        assert_eq!(S3Profile::all().len(), S3Profile::names().len());
    }

    #[test]
    fn the_list_is_the_table_with_its_limits() {
        let l = profile_list();
        assert_eq!(l.first().map(|e| e.name.as_str()), Some("generic"));
        assert_eq!(l.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), S3Profile::names());
        for e in &l {
            assert_eq!(e.profile.name, e.name, "{} resolves to itself", e.name);
            assert!(!e.vendor.is_empty() && !e.product.is_empty(), "{}", e.name);
            for a in &e.aliases {
                assert_eq!(S3Profile::named(a).name, e.name, "alias {a}");
            }
        }
        let rgw = l.iter().find(|e| e.name == "rgw").unwrap();
        assert_eq!(rgw.aliases, ["ceph", "ceph-rgw", "rados"]);
        assert_eq!(rgw.profile.multipart_floor, 5 * 1024 * 1024);
        // no alias is claimed twice, and none is another profile's name
        let mut seen = std::collections::BTreeSet::new();
        for d in PROFILES {
            assert!(seen.insert(d.name), "{}", d.name);
        }
        for d in PROFILES {
            for a in d.aliases {
                assert!(seen.insert(a), "alias {a} claimed twice");
            }
        }
        assert_eq!(S3Profile::canonical(" Ceph "), Some("rgw"));
        assert_eq!(S3Profile::canonical("nobody"), None);
    }
}
