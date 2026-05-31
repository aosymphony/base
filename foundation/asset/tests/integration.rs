//! End-to-end integration test for asset.
//!
//! Builds a small datacenter topology, exercises the full CRUD/query
//! surface, runs identity merge, traverses the graph, and round-trips
//! through MessagePack.

use ::foundation_asset::*;
use std::collections::HashSet;

fn sighting(observer: &str, src: DiscoverySource) -> ProvenanceRecord {
    let confidence = src.default_confidence();
    ProvenanceRecord::new(src, Fabric::EthernetL2 { vlan: Some(100) }, confidence, observer)
}

#[test]
fn full_topology_lifecycle() {
    let store = InMemoryStore::new();

    // ── Compute hosts ──
    let web = Asset::new(
        IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "web-01",
        AssetMeta::Compute(ComputeMeta {
            hostname: Some("web-01".into()),
            cpu_count: Some(16),
            ..Default::default()
        }),
        sighting("agent-1", DiscoverySource::Agent),
    );
    let db = Asset::new(
        IdentityKey::Mac { address: "00:1b:21:3c:4d:5f".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "db-01",
        AssetMeta::Compute(ComputeMeta {
            hostname: Some("db-01".into()),
            cpu_count: Some(32),
            ..Default::default()
        }),
        sighting("agent-1", DiscoverySource::Agent),
    );

    // ── Network ──
    let switch = Asset::new(
        IdentityKey::Mac { address: "aa:bb:cc:dd:ee:ff".into() },
        AssetKind::Network(NetworkKind::Switch),
        "sw-01",
        AssetMeta::Network(NetworkMeta {
            vendor: Some("Cisco".into()),
            port_count: Some(48),
            ..Default::default()
        }),
        sighting("snmp-poller", DiscoverySource::Snmp),
    );
    let router = Asset::new(
        IdentityKey::Ip { address: "10.0.0.1".into(), family: IpFamily::V4 },
        AssetKind::Network(NetworkKind::Router),
        "r-01",
        AssetMeta::Network(NetworkMeta::default()),
        sighting("snmp-poller", DiscoverySource::Snmp),
    );

    // ── Storage ──
    let array = Asset::new(
        IdentityKey::Wwn { wwn: "50:06:01:60:c0:20:12:34".into() },
        AssetKind::Storage(StorageKind::Array),
        "array-01",
        AssetMeta::Storage(StorageMeta {
            vendor: Some("NetApp".into()),
            ..Default::default()
        }),
        sighting("storage-api", DiscoverySource::StorageApi),
    );

    // ── Data ──
    let database = Asset::new(
        IdentityKey::Opaque {
            namespace: "postgres".into(),
            value: "db-01:5432/orders".into(),
        },
        AssetKind::Data(DataKind::Database),
        "orders-db",
        AssetMeta::Data(DataMeta {
            engine: Some("postgresql".into()),
            version: Some("16.1".into()),
            classification: Some(DataClassification::Confidential),
            ..Default::default()
        }),
        sighting("agent-1", DiscoverySource::Agent),
    );

    let web_id = web.id;
    let db_id = db.id;
    let sw_id = switch.id;
    let r_id = router.id;
    let arr_id = array.id;
    let database_id = database.id;

    store.put_asset(web).unwrap();
    store.put_asset(db).unwrap();
    store.put_asset(switch).unwrap();
    store.put_asset(router).unwrap();
    store.put_asset(array).unwrap();
    store.put_asset(database).unwrap();

    // ── Wire up the topology ──
    store.put_relationship(Relationship::new(
        web_id, sw_id, RelationshipKind::ConnectedTo,
        sighting("snmp-poller", DiscoverySource::Snmp))).unwrap();
    store.put_relationship(Relationship::new(
        db_id, sw_id, RelationshipKind::ConnectedTo,
        sighting("snmp-poller", DiscoverySource::Snmp))).unwrap();
    store.put_relationship(Relationship::new(
        sw_id, r_id, RelationshipKind::ConnectedTo,
        sighting("snmp-poller", DiscoverySource::Snmp))).unwrap();
    store.put_relationship(Relationship::new(
        web_id, db_id, RelationshipKind::DependsOn,
        sighting("agent-1", DiscoverySource::Agent))).unwrap();
    store.put_relationship(Relationship::new(
        db_id, arr_id, RelationshipKind::HostedOn,
        sighting("storage-api", DiscoverySource::StorageApi))).unwrap();
    store.put_relationship(Relationship::new(
        database_id, db_id, RelationshipKind::HostedOn,
        sighting("agent-1", DiscoverySource::Agent))).unwrap();

    // ── Stats sanity ──
    let stats = store.stats().unwrap();
    assert_eq!(stats.asset_count, 6);
    assert_eq!(stats.relationship_count, 6);
    assert_eq!(stats.by_category.get("compute"), Some(&2));
    assert_eq!(stats.by_category.get("network"), Some(&2));
    assert_eq!(stats.by_category.get("storage"), Some(&1));
    assert_eq!(stats.by_category.get("data"), Some(&1));

    // ── Query by category + tag ──
    let compute = store.query(&AssetQuery::new().category("compute")).unwrap();
    assert_eq!(compute.len(), 2);

    // ── Identity-keyed lookup ──
    let by_wwn = store
        .asset_by_identity(&IdentityKey::Wwn { wwn: "50:06:01:60:C0:20:12:34".into() })
        .unwrap();
    assert!(by_wwn.is_some());
    assert_eq!(by_wwn.unwrap().name, "array-01");

    // ── 2-hop traversal: from web-01, expect to reach sw-01 and (via sw-01) r-01 and db-01 ──
    let reachable = store.traverse(&TraversalQuery {
        root: web_id,
        max_depth: 2,
        allowed_kinds: None,
        direction: IoDirection::Outgoing,
    }).unwrap();
    let names: HashSet<String> = reachable.iter().map(|a| a.name.clone()).collect();
    assert!(names.contains("web-01"));
    assert!(names.contains("sw-01"));
    assert!(names.contains("db-01"));
    assert!(names.contains("r-01"));

    // ── Identity merge: re-discover web-01 by FQDN, merge it with the MAC-keyed asset ──
    let web_by_fqdn = Asset::new(
        IdentityKey::Fqdn { name: "web-01.example.com".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "web-01",
        AssetMeta::Compute(ComputeMeta::default()),
        sighting("agent-2", DiscoverySource::Agent),
    );
    let fqdn_id = web_by_fqdn.id;
    store.put_asset(web_by_fqdn).unwrap();
    assert_eq!(store.stats().unwrap().asset_count, 7);

    let merged = store.merge_identities(&web_id, &fqdn_id).unwrap();
    assert_eq!(merged.id, web_id);
    assert!(merged.aliases.iter().any(|a| matches!(a, IdentityKey::Fqdn { .. })));
    assert_eq!(store.stats().unwrap().asset_count, 6);

    // After merge, looking up by either identity finds the same asset.
    let from_mac = store
        .asset_by_identity(&IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() })
        .unwrap()
        .unwrap();
    let from_fqdn = store
        .asset_by_identity(&IdentityKey::Fqdn { name: "web-01.example.com".into() })
        .unwrap()
        .unwrap();
    assert_eq!(from_mac.id, from_fqdn.id);

    // ── MessagePack roundtrip on the merged asset ──
    let bytes = merged.to_msgpack().unwrap();
    let back = Asset::from_msgpack(&bytes).unwrap();
    assert_eq!(back.id, merged.id);
    assert_eq!(back.aliases, merged.aliases);
    assert_eq!(back.provenance.len(), merged.provenance.len());
}

#[test]
fn merge_collapses_duplicate_edges() {
    let store = InMemoryStore::new();

    let host_a = Asset::new(
        IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "host-a",
        AssetMeta::Compute(ComputeMeta::default()),
        sighting("o", DiscoverySource::Snmp),
    );
    let host_b = Asset::new(
        IdentityKey::Fqdn { name: "host-a.example.com".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "host-a",
        AssetMeta::Compute(ComputeMeta::default()),
        sighting("o", DiscoverySource::Agent),
    );
    let switch = Asset::new(
        IdentityKey::Mac { address: "aa:bb:cc:dd:ee:ff".into() },
        AssetKind::Network(NetworkKind::Switch),
        "sw-01",
        AssetMeta::Network(NetworkMeta::default()),
        sighting("o", DiscoverySource::Snmp),
    );

    let a_id = host_a.id;
    let b_id = host_b.id;
    let sw_id = switch.id;

    store.put_asset(host_a).unwrap();
    store.put_asset(host_b).unwrap();
    store.put_asset(switch).unwrap();

    store.put_relationship(Relationship::new(
        a_id, sw_id, RelationshipKind::ConnectedTo,
        sighting("o", DiscoverySource::Snmp))).unwrap();
    store.put_relationship(Relationship::new(
        b_id, sw_id, RelationshipKind::ConnectedTo,
        sighting("o", DiscoverySource::Agent))).unwrap();

    assert_eq!(store.stats().unwrap().relationship_count, 2);

    store.merge_identities(&a_id, &b_id).unwrap();

    // The two parallel edges collapsed into one with two sightings.
    assert_eq!(store.stats().unwrap().relationship_count, 1);
    let edges = store.relationships_from(&a_id).unwrap();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].provenance.len(), 2);
}

#[test]
fn put_asset_validates_identity() {
    let store = InMemoryStore::new();
    let bad = Asset::new(
        IdentityKey::Mac { address: "not a mac".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "broken",
        AssetMeta::Compute(ComputeMeta::default()),
        sighting("o", DiscoverySource::Snmp),
    );
    assert!(store.put_asset(bad).is_err());
}

#[test]
fn put_relationship_rejects_missing_endpoint() {
    let store = InMemoryStore::new();
    let host = Asset::new(
        IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "host",
        AssetMeta::Compute(ComputeMeta::default()),
        sighting("o", DiscoverySource::Snmp),
    );
    let host_id = host.id;
    store.put_asset(host).unwrap();

    let phantom = AssetId::from_bytes(b"phantom");
    let result = store.put_relationship(Relationship::new(
        host_id, phantom, RelationshipKind::ConnectedTo,
        sighting("o", DiscoverySource::Snmp),
    ));
    assert!(result.is_err());
}

#[test]
fn traversal_with_kind_filter() {
    let store = InMemoryStore::new();
    let host = Asset::new(
        IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "host",
        AssetMeta::Compute(ComputeMeta::default()),
        sighting("o", DiscoverySource::Snmp),
    );
    let switch = Asset::new(
        IdentityKey::Mac { address: "aa:bb:cc:dd:ee:ff".into() },
        AssetKind::Network(NetworkKind::Switch),
        "sw",
        AssetMeta::Network(NetworkMeta::default()),
        sighting("o", DiscoverySource::Snmp),
    );
    let array = Asset::new(
        IdentityKey::Wwn { wwn: "50:06:01:60:c0:20:12:34".into() },
        AssetKind::Storage(StorageKind::Array),
        "arr",
        AssetMeta::Storage(StorageMeta::default()),
        sighting("o", DiscoverySource::StorageApi),
    );

    let h = host.id;
    let s = switch.id;
    let a = array.id;
    store.put_asset(host).unwrap();
    store.put_asset(switch).unwrap();
    store.put_asset(array).unwrap();

    store.put_relationship(Relationship::new(h, s, RelationshipKind::ConnectedTo, sighting("o", DiscoverySource::Snmp))).unwrap();
    store.put_relationship(Relationship::new(h, a, RelationshipKind::HostedOn, sighting("o", DiscoverySource::StorageApi))).unwrap();

    // With no filter — should reach both neighbours.
    let all = store.traverse(&TraversalQuery {
        root: h,
        max_depth: 1,
        allowed_kinds: None,
        direction: IoDirection::Outgoing,
    }).unwrap();
    let ids: HashSet<AssetId> = all.iter().map(|x| x.id).collect();
    assert!(ids.contains(&s));
    assert!(ids.contains(&a));

    // With ConnectedTo filter — should only reach the switch.
    let filtered = store.traverse(&TraversalQuery {
        root: h,
        max_depth: 1,
        allowed_kinds: Some(vec![RelationshipKind::ConnectedTo]),
        direction: IoDirection::Outgoing,
    }).unwrap();
    let ids: HashSet<AssetId> = filtered.iter().map(|x| x.id).collect();
    assert!(ids.contains(&s));
    assert!(!ids.contains(&a));
}

#[test]
fn cross_category_query() {
    let store = InMemoryStore::new();
    store.put_asset(Asset::new(
        IdentityKey::Mac { address: "00:1b:21:3c:4d:01".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "host-1",
        AssetMeta::Compute(ComputeMeta::default()),
        sighting("o", DiscoverySource::Agent),
    )).unwrap();
    store.put_asset(Asset::new(
        IdentityKey::Mac { address: "00:1b:21:3c:4d:02".into() },
        AssetKind::Compute(ComputeKind::VirtualMachine),
        "vm-1",
        AssetMeta::Compute(ComputeMeta::default()),
        sighting("o", DiscoverySource::Agent),
    )).unwrap();
    store.put_asset(Asset::new(
        IdentityKey::Wwn { wwn: "50:06:01:60:c0:20:12:34".into() },
        AssetKind::Storage(StorageKind::Lun),
        "lun-1",
        AssetMeta::Storage(StorageMeta::default()),
        sighting("o", DiscoverySource::StorageApi),
    )).unwrap();

    let compute = store.query(&AssetQuery::new().category("compute")).unwrap();
    assert_eq!(compute.len(), 2);
    let storage = store.query(&AssetQuery::new().category("storage")).unwrap();
    assert_eq!(storage.len(), 1);
    let by_name = store.query(&AssetQuery::new().name_contains("vm")).unwrap();
    assert_eq!(by_name.len(), 1);
    assert_eq!(by_name[0].name, "vm-1");
}
