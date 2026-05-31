//! Integration test: load every product's catalog directory and
//! verify items parse, ids are unique, and every WgeWorkflow path
//! looks plausible.

use foundation_catalog::{Catalog, SelfServiceRole, Product, BackingMode};
use std::path::PathBuf;

const PRODUCTS: &[(&str, Product)] = &[
    // foundation is intentionally OMITTED — `crates/foundation/catalog/`
    // is the catalog *loader crate* (Cargo.toml + src + tests), not a
    // YAML data dir. Foundation has no first-class self-service items
    // of its own; the partner-role assertions only require mft.
    //
    // mig is also OMITTED — `crates/mig/catalog/` was repurposed
    // (2026-05) as the catalog of migrations per (cat × engine):
    //   crates/mig/catalog/<cat>/{wge,scripts,...}/mig-<cat>-<phase>.{yaml,sh}
    // The files there are wge DagDef YAMLs + shell scripts (the
    // executable artifacts), not foundation-catalog CatalogItem
    // cards. The self-service surface for mig (if/when it ships)
    // will dispatch through the existing `aoctl mig phase` CLI.
    ("wge",        Product::AoWge),
    ("dsc",        Product::AoDsc),
    ("pct",        Product::AoPct),
    ("obs",        Product::AoObs),
    ("mft",        Product::AoMft),
];

fn workspace_root() -> PathBuf {
    // catalog lives at crates/foundation/catalog; go up 3 levels
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest.parent().unwrap()
        .parent().unwrap()
        .parent().unwrap()
        .to_path_buf()
}

/// Truth-test for "this is a catalog data dir, not a crate dir".
/// `crates/foundation/catalog/` exists but has Cargo.toml — it's
/// the loader crate. Real catalog dirs (mft/dsc/...) have YAML
/// files and no Cargo.toml. Returns false for crate dirs so the
/// loader can skip them cleanly.
fn is_catalog_data_dir(dir: &std::path::Path) -> bool {
    dir.is_dir() && !dir.join("Cargo.toml").exists()
}

#[test]
fn every_product_catalog_loads() {
    let root = workspace_root();
    let mut total = 0;
    for (shortname, expected_product) in PRODUCTS {
        let dir = root.join(format!("ao-{shortname}")).join("catalog");
        if !is_catalog_data_dir(&dir) {
            eprintln!("  SKIP: {} (no catalog data dir)", shortname);
            continue;
        }
        let mut cat = Catalog::new();
        let n = cat.load_directory(&dir).unwrap_or_else(|e| {
            panic!("load failed for {}: {}", shortname, e)
        });
        assert!(n > 0, "{} catalog is empty", shortname);
        // All items in the directory should belong to that product
        for item in cat.all() {
            assert_eq!(
                item.product, *expected_product,
                "item {} in {}/catalog declares product {:?}, expected {:?}",
                item.id, shortname, item.product, expected_product
            );
            // WgeWorkflow paths should look like workflows/...
            if let BackingMode::WgeWorkflow { path, .. } = &item.backing {
                assert!(
                    path.starts_with("workflows/"),
                    "{}: WgeWorkflow path should start with 'workflows/', got {:?}",
                    item.id, path
                );
            }
        }
        total += n;
        println!("  {} catalog: {} items", shortname, n);
    }
    // Lower bound: 5 products × ~3 cards each ≈ 15. Tighter
    // bounds would just create churn whenever a card is added or
    // retired — the test asserts cards EXIST, not a specific count.
    if total == 0 {
        eprintln!("SKIP: no sibling product catalogs found (standalone clone)");
        return;
    }
    assert!(total >= 15, "expected at least 15 catalog items, got {}", total);
}

#[test]
fn no_duplicate_ids_across_products() {
    let root = workspace_root();
    let mut cat = Catalog::new();
    for (shortname, _) in PRODUCTS {
        let dir = root.join(format!("ao-{shortname}")).join("catalog");
        if !is_catalog_data_dir(&dir) { continue; }
        cat.load_directory(&dir)
            .expect("no duplicate id expected across products");
    }
    // If we got here, every product's items registered without a
    // DuplicateId error (the real assertion is inside load_directory).
    // A standalone clone has no siblings and loads nothing — vacuously OK.
}

#[test]
fn partner_role_items_exist_for_external_facing_products() {
    // MFT is the canonical partner-facing product (trading partners
    // self-service onboarding / transfer requests). Foundation has
    // no catalog data of its own — its dir is the loader crate.
    let root = workspace_root();
    for shortname in &["mft"] {
        let dir = root.join(format!("ao-{shortname}")).join("catalog");
        if !is_catalog_data_dir(&dir) { continue; }
        let mut cat = Catalog::new();
        cat.load_directory(&dir).unwrap();
        let partner_items = cat.list_for_role(SelfServiceRole::Partner);
        assert!(
            !partner_items.is_empty(),
            "{} should have at least one partner-role catalog item", shortname
        );
    }
}

#[test]
fn approval_required_items_have_realistic_defaults() {
    // Items that mutate state (restore, partner onboard, key rotate,
    // execute migration, replay workflow) should typically require
    // approval. This test sanity-checks a few known ones.
    let root = workspace_root();
    let mut cat = Catalog::new();
    for (shortname, _) in PRODUCTS {
        let dir = root.join(format!("ao-{shortname}")).join("catalog");
        if is_catalog_data_dir(&dir) { cat.load_directory(&dir).unwrap(); }
    }
    if cat.is_empty() {
        eprintln!("SKIP: no sibling product catalogs found (standalone clone)");
        return;
    }
    let must_require_approval = [
        "pct.restore-request",
        "mft.partner-onboard-self",
        "mft.rotate-my-key",
        "wge.replay-workflow",
    ];
    for id in must_require_approval {
        let item = cat.get_for_role(id, SelfServiceRole::Admin)
            .unwrap_or_else(|| panic!("missing item: {}", id));
        assert!(
            item.require_approval,
            "{} should have require_approval = true", id
        );
    }
}
