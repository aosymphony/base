//! `asset` — AO Platform asset engine CLI.
//!
//! kubectl-style nested commands. Top-level nouns: `asset`,
//! `relationship`, `store`, `demo`. Each noun has verb subcommands.
//!
//! Run `asset --help` for the top-level overview, or
//! `asset <noun> --help` for verb listings.

use ::foundation_asset::*;
use base_cli_common::{examples, GlobalArgs, Timer, KUBECTL_HELP_TEMPLATE};
use clap::{Parser, Subcommand, ValueEnum};
use std::process::ExitCode;

// ═════════════════════════════════════════════════════════════════
// Top-level CLI
// ═════════════════════════════════════════════════════════════════

#[derive(Parser)]
#[command(
    name = "asset",
    version,
    about = "AO Platform asset engine CLI",
    long_about = "Content-addressed cross-fabric asset graph CLI. \
                  Manage assets, relationships, and the asset store \
                  via nested noun-first subcommands.",
    help_template = KUBECTL_HELP_TEMPLATE,
    after_help = examples!{
        "Run the built-in demo" => "asset demo run",
        "Show store statistics" => "asset store stats",
        "List compute assets" => "asset asset list --category compute",
        "Look up an asset by MAC" => "asset asset lookup --kind mac --value 00:1b:21:3c:4d:5e",
        "Run with elapsed time" => "asset --elapsed demo run",
    }
)]
struct Cli {
    #[command(flatten)]
    globals: GlobalArgs,

    #[command(subcommand)]
    command: TopCommand,
}

#[derive(Subcommand)]
enum TopCommand {
    /// Manage individual assets
    #[command(subcommand)]
    Asset(AssetCmd),

    /// Manage relationships (edges) between assets
    #[command(subcommand)]
    Relationship(RelationshipCmd),

    /// Store-level operations: stats, merge, etc.
    #[command(subcommand)]
    Store(StoreCmd),

    /// Built-in demos showcasing the asset engine
    #[command(subcommand)]
    Demo(DemoCmd),
}

// ═════════════════════════════════════════════════════════════════
// Noun: asset
// ═════════════════════════════════════════════════════════════════

#[derive(Subcommand)]
#[command(
    about = "Manage individual assets",
    after_help = examples!{
        "List all assets" => "asset asset list",
        "List only compute assets" => "asset asset list --category compute",
        "Filter by name substring" => "asset asset list --name web",
        "Look up an asset by FQDN" => "asset asset lookup --kind fqdn --value web-01.example.com",
        "Show asset details by ID" => "asset asset get a1b2c3d4e5f60718",
    }
)]
enum AssetCmd {
    /// Show one asset by its content-addressed ID (full or short hex)
    #[command(after_help = examples!{
        "Get a single asset by short ID" => "asset asset get a1b2c3d4e5f60718",
    })]
    Get {
        /// Asset ID — 64-char hex (full) or 16-char hex (short)
        id: String,
    },

    /// List assets matching a filter
    #[command(after_help = examples!{
        "List everything" => "asset asset list",
        "List storage assets" => "asset asset list --category storage",
        "List with name filter" => "asset asset list --name backup",
        "Cap results" => "asset asset list --limit 10",
    })]
    List {
        /// Filter by category: compute | storage | network | data
        #[arg(long)]
        category: Option<String>,

        /// Show only assets whose name contains this substring
        #[arg(long)]
        name: Option<String>,

        /// Maximum number of results
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },

    /// Find an asset by its identity key
    #[command(after_help = examples!{
        "Look up by MAC" => "asset asset lookup --kind mac --value 00:1b:21:3c:4d:5e",
        "Look up by FQDN" => "asset asset lookup --kind fqdn --value web-01.example.com",
        "Look up by WWN" => "asset asset lookup --kind wwn --value 50:06:01:60:c0:20:12:34",
    })]
    Lookup {
        /// Identity key kind
        #[arg(long, value_enum)]
        kind: KeyKind,

        /// Identity key value
        #[arg(long)]
        value: String,
    },
}

// ═════════════════════════════════════════════════════════════════
// Noun: relationship
// ═════════════════════════════════════════════════════════════════

#[derive(Subcommand)]
#[command(
    about = "Manage relationships (edges) between assets",
    after_help = examples!{
        "List edges from an asset by MAC" => "asset relationship list --kind mac --value 00:1b:21:3c:4d:5e",
        "Walk 3 hops from an asset" => "asset relationship traverse --kind mac --value 00:1b:21:3c:4d:5e --depth 3",
    }
)]
enum RelationshipCmd {
    /// List relationships involving an asset
    #[command(after_help = examples!{
        "Outgoing edges" => "asset relationship list --kind mac --value 00:1b:21:3c:4d:5e --direction out",
        "Incoming edges" => "asset relationship list --kind fqdn --value db.example.com --direction in",
        "Both directions" => "asset relationship list --kind mac --value 00:1b:21:3c:4d:5e --direction both",
    })]
    List {
        /// Identity key kind
        #[arg(long, value_enum)]
        kind: KeyKind,
        /// Identity key value
        #[arg(long)]
        value: String,
        /// IoDirection: out | in | both
        #[arg(long, default_value = "out")]
        direction: String,
    },

    /// Traverse the graph N hops from an asset
    #[command(after_help = examples!{
        "2-hop walk from a host" => "asset relationship traverse --kind mac --value 00:1b:21:3c:4d:5e --depth 2",
    })]
    Traverse {
        #[arg(long, value_enum)]
        kind: KeyKind,
        #[arg(long)]
        value: String,
        /// Maximum hops
        #[arg(long, default_value_t = 2)]
        depth: usize,
    },
}

// ═════════════════════════════════════════════════════════════════
// Noun: store
// ═════════════════════════════════════════════════════════════════

#[derive(Subcommand)]
#[command(
    about = "Store-level operations",
    after_help = examples!{
        "Show aggregate stats" => "asset store stats",
        "Merge two identities" => "asset store merge a1b2c3d4 e5f60718",
    }
)]
enum StoreCmd {
    /// Show aggregate statistics for the demo store
    Stats,

    /// Merge two assets that refer to the same physical thing
    #[command(after_help = examples!{
        "Merge by short IDs" => "asset store merge a1b2c3d4 e5f60718",
    })]
    Merge {
        /// The primary asset (the merge winner)
        primary: String,
        /// The secondary asset (absorbed into primary)
        secondary: String,
    },
}

// ═════════════════════════════════════════════════════════════════
// Noun: demo
// ═════════════════════════════════════════════════════════════════

#[derive(Subcommand)]
#[command(
    about = "Built-in demos",
    after_help = examples!{
        "Run the standard demo" => "asset demo run",
        "Show identity merge in action" => "asset demo merge",
    }
)]
enum DemoCmd {
    /// Build the example datacenter topology, dump assets and edges
    #[command(after_help = examples!{
        "Standard demo" => "asset demo run",
        "Demo with elapsed time" => "asset --elapsed demo run",
    })]
    Run,

    /// Show identity-merge in action: same host found via two identities
    Merge,
}

// ═════════════════════════════════════════════════════════════════
// Identity key kind
// ═════════════════════════════════════════════════════════════════

#[derive(Copy, Clone, ValueEnum)]
enum KeyKind {
    Mac,
    Ip,
    Fqdn,
    Wwn,
    Guid,
}

impl KeyKind {
    fn build(self, value: &str) -> AssetResult<IdentityKey> {
        let key = match self {
            KeyKind::Mac => IdentityKey::Mac { address: value.into() },
            KeyKind::Ip => {
                let family = if value.contains(':') { IpFamily::V6 } else { IpFamily::V4 };
                IdentityKey::Ip { address: value.into(), family }
            }
            KeyKind::Fqdn => IdentityKey::Fqdn { name: value.into() },
            KeyKind::Wwn => IdentityKey::Wwn { wwn: value.into() },
            KeyKind::Guid => IdentityKey::Guid { guid: value.into() },
        };
        key.validate()?;
        Ok(key)
    }
}

// ═════════════════════════════════════════════════════════════════
// Demo topology builder
// ═════════════════════════════════════════════════════════════════

/// Topology:
///   web-01 ─connected_to─► sw-01 ─connected_to─► r-01
///   db-01  ─connected_to─► sw-01
///   web-01 ─depends_on──► db-01
///   db-01  ─hosted_on───► array-01
fn build_demo_store() -> AssetResult<InMemoryStore> {
    let store = InMemoryStore::new();
    let observer = "demo-cli";

    let snmp = || ProvenanceRecord::new(
        DiscoverySource::Snmp,
        Fabric::EthernetL2 { vlan: Some(100) },
        0.92,
        observer,
    );
    let agent = || ProvenanceRecord::new(
        DiscoverySource::Agent,
        Fabric::IpL3 { subnet: Some("10.10.0.0/24".into()) },
        0.98,
        observer,
    );
    let storage_api = || ProvenanceRecord::new(
        DiscoverySource::StorageApi,
        Fabric::FibreChannel { fabric_id: Some("fab-a".into()) },
        0.95,
        observer,
    );

    let mut web = Asset::new(
        IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "web-01",
        AssetMeta::Compute(ComputeMeta {
            hostname: Some("web-01".into()),
            os: Some("Linux".into()),
            cpu_count: Some(16),
            memory_mb: Some(65536),
            power_state: Some(PowerState::Running),
            ..Default::default()
        }),
        agent(),
    );
    web.tags.insert("prod".into());
    web.tags.insert("frontend".into());

    let mut db = Asset::new(
        IdentityKey::Mac { address: "00:1b:21:3c:4d:5f".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "db-01",
        AssetMeta::Compute(ComputeMeta {
            hostname: Some("db-01".into()),
            os: Some("Linux".into()),
            cpu_count: Some(32),
            memory_mb: Some(131072),
            power_state: Some(PowerState::Running),
            ..Default::default()
        }),
        agent(),
    );
    db.tags.insert("prod".into());
    db.tags.insert("database".into());

    let switch = Asset::new(
        IdentityKey::Mac { address: "aa:bb:cc:dd:ee:ff".into() },
        AssetKind::Network(NetworkKind::Switch),
        "sw-01",
        AssetMeta::Network(NetworkMeta {
            vendor: Some("Cisco".into()),
            model: Some("Nexus 9000".into()),
            port_count: Some(48),
            link_speed_mbps: Some(10_000),
            mtu: Some(9216),
            ..Default::default()
        }),
        snmp(),
    );

    let router = Asset::new(
        IdentityKey::Ip { address: "10.10.0.1".into(), family: IpFamily::V4 },
        AssetKind::Network(NetworkKind::Router),
        "r-01",
        AssetMeta::Network(NetworkMeta {
            vendor: Some("Juniper".into()),
            model: Some("MX204".into()),
            cidr: Some("10.10.0.0/24".into()),
            ..Default::default()
        }),
        snmp(),
    );

    let array = Asset::new(
        IdentityKey::Wwn { wwn: "50:06:01:60:c0:20:12:34".into() },
        AssetKind::Storage(StorageKind::Array),
        "array-01",
        AssetMeta::Storage(StorageMeta {
            vendor: Some("NetApp".into()),
            model: Some("AFF A800".into()),
            capacity_bytes: Some(100 * 1024 * 1024 * 1024 * 1024),
            encryption: Some(EncryptionStatus::AtRest),
            ..Default::default()
        }),
        storage_api(),
    );

    let web_id = web.id;
    let db_id = db.id;
    let sw_id = switch.id;
    let r_id = router.id;
    let arr_id = array.id;

    store.put_asset(web)?;
    store.put_asset(db)?;
    store.put_asset(switch)?;
    store.put_asset(router)?;
    store.put_asset(array)?;

    store.put_relationship(Relationship::new(web_id, sw_id, RelationshipKind::ConnectedTo, snmp()))?;
    store.put_relationship(Relationship::new(db_id, sw_id, RelationshipKind::ConnectedTo, snmp()))?;
    store.put_relationship(Relationship::new(sw_id, r_id, RelationshipKind::ConnectedTo, snmp()))?;
    store.put_relationship(Relationship::new(web_id, db_id, RelationshipKind::DependsOn, agent()))?;
    store.put_relationship(Relationship::new(db_id, arr_id, RelationshipKind::HostedOn, storage_api()))?;

    Ok(store)
}

// ═════════════════════════════════════════════════════════════════
// Print helpers
// ═════════════════════════════════════════════════════════════════

fn print_stats(store: &InMemoryStore) -> AssetResult<()> {
    let s = store.stats()?;
    println!("Assets:        {}", s.asset_count);
    println!("Relationships: {}", s.relationship_count);
    println!("Identity keys: {}", s.identity_alias_count);
    println!("By category:");
    let mut entries: Vec<_> = s.by_category.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    for (cat, count) in entries {
        println!("  {:<10} {}", cat, count);
    }
    Ok(())
}

fn print_asset_short(a: &Asset) {
    println!(
        "  [{}] {:<10} {:<14} {}",
        a.id.short(),
        a.kind.category(),
        a.kind.subtype(),
        a.name
    );
}

fn print_asset_full(a: &Asset) {
    println!("Asset {}", a.id);
    println!("  name:       {}", a.name);
    println!("  kind:       {}", a.kind.label());
    println!("  primary:    {}", a.primary_identity.label());
    if !a.aliases.is_empty() {
        let aliases: Vec<String> = a.aliases.iter().map(|k| k.label()).collect();
        println!("  aliases:    {}", aliases.join(", "));
    }
    if !a.tags.is_empty() {
        let mut tags: Vec<_> = a.tags.iter().cloned().collect();
        tags.sort();
        println!("  tags:       {}", tags.join(", "));
    }
    println!("  first_seen: {}", a.first_seen);
    println!("  last_seen:  {}", a.last_seen);
    println!("  sightings:  {}", a.provenance.len());
    println!("  confidence: {:.2}", a.max_confidence());
}

/// Find an asset by either a full hex ID or its 16-char short prefix.
fn find_asset_by_id_str(store: &InMemoryStore, id_str: &str) -> AssetResult<Asset> {
    if id_str.len() == 64 {
        let id: AssetId = id_str.parse()?;
        store.get_asset(&id)?.ok_or_else(|| AssetError::NotFound(id_str.into()))
    } else {
        let needle = id_str.to_lowercase();
        for a in store.all_assets()? {
            if a.id.to_hex().starts_with(&needle) {
                return Ok(a);
            }
        }
        Err(AssetError::NotFound(id_str.into()))
    }
}

// ═════════════════════════════════════════════════════════════════
// Subcommand handlers
// ═════════════════════════════════════════════════════════════════

fn run_asset_get(id: String) -> AssetResult<()> {
    let store = build_demo_store()?;
    let a = find_asset_by_id_str(&store, &id)?;
    print_asset_full(&a);
    Ok(())
}

fn run_asset_list(category: Option<String>, name: Option<String>, limit: usize) -> AssetResult<()> {
    let store = build_demo_store()?;
    let mut q = AssetQuery::new().limit(limit);
    if let Some(c) = category {
        q = q.category(c);
    }
    if let Some(n) = name {
        q = q.name_contains(n);
    }
    let results = store.query(&q)?;
    if results.is_empty() {
        println!("(no assets match)");
    } else {
        for a in &results {
            print_asset_short(a);
        }
        println!();
        println!("{} asset(s)", results.len());
    }
    Ok(())
}

fn run_asset_lookup(kind: KeyKind, value: String) -> AssetResult<()> {
    let store = build_demo_store()?;
    let key = kind.build(&value)?;
    match store.asset_by_identity(&key)? {
        Some(a) => print_asset_full(&a),
        None => println!("(no asset matches identity {})", key.label()),
    }
    Ok(())
}

fn run_relationship_list(kind: KeyKind, value: String, direction: String) -> AssetResult<()> {
    let store = build_demo_store()?;
    let key = kind.build(&value)?;
    let asset = store
        .asset_by_identity(&key)?
        .ok_or_else(|| AssetError::NotFound(key.label()))?;
    let id = asset.id;
    println!("Edges for {}:", asset.name);
    match direction.as_str() {
        "out" => {
            for r in store.relationships_from(&id)? {
                println!("  → {:?}  to {}", r.kind, r.to.short());
            }
        }
        "in" => {
            for r in store.relationships_to(&id)? {
                println!("  ← {:?}  from {}", r.kind, r.from.short());
            }
        }
        "both" => {
            for r in store.relationships_from(&id)? {
                println!("  → {:?}  to {}", r.kind, r.to.short());
            }
            for r in store.relationships_to(&id)? {
                println!("  ← {:?}  from {}", r.kind, r.from.short());
            }
        }
        other => return Err(AssetError::Query(format!("invalid direction '{}'", other))),
    }
    Ok(())
}

fn run_relationship_traverse(kind: KeyKind, value: String, depth: usize) -> AssetResult<()> {
    let store = build_demo_store()?;
    let key = kind.build(&value)?;
    let root = store
        .asset_by_identity(&key)?
        .ok_or_else(|| AssetError::NotFound(key.label()))?;

    let visited = store.traverse(&TraversalQuery {
        root: root.id,
        max_depth: depth,
        allowed_kinds: None,
        direction: IoDirection::Both,
    })?;

    println!("Reachable from {} within {} hops:", root.name, depth);
    for a in visited {
        print_asset_short(&a);
    }
    Ok(())
}

fn run_store_stats() -> AssetResult<()> {
    let store = build_demo_store()?;
    print_stats(&store)
}

fn run_store_merge(primary: String, secondary: String) -> AssetResult<()> {
    let store = build_demo_store()?;
    let p = find_asset_by_id_str(&store, &primary)?;
    let s = find_asset_by_id_str(&store, &secondary)?;
    let merged = store.merge_identities(&p.id, &s.id)?;
    println!("Merged. New primary asset:");
    print_asset_full(&merged);
    Ok(())
}

fn run_demo_run() -> AssetResult<()> {
    let store = build_demo_store()?;
    println!("─── asset demo ───");
    print_stats(&store)?;
    println!();
    println!("All assets:");
    for a in store.all_assets()? {
        print_asset_short(&a);
    }
    println!();
    println!("Outgoing edges from web-01:");
    let web_id = IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() }.asset_id();
    for r in store.relationships_from(&web_id)? {
        println!("  → {:?}  ({})", r.kind, r.to.short());
    }
    Ok(())
}

fn run_demo_merge() -> AssetResult<()> {
    let store = InMemoryStore::new();
    let observer = "merge-demo";

    let by_mac = Asset::new(
        IdentityKey::Mac { address: "00:1b:21:3c:4d:5e".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "web-01",
        AssetMeta::Compute(ComputeMeta::default()),
        ProvenanceRecord::new(
            DiscoverySource::PassiveScan,
            Fabric::EthernetL2 { vlan: Some(100) },
            0.7,
            observer,
        ),
    );

    let by_fqdn = Asset::new(
        IdentityKey::Fqdn { name: "web-01.example.com".into() },
        AssetKind::Compute(ComputeKind::PhysicalHost),
        "web-01",
        AssetMeta::Compute(ComputeMeta::default()),
        ProvenanceRecord::new(
            DiscoverySource::Agent,
            Fabric::IpL3 { subnet: Some("10.10.0.0/24".into()) },
            0.98,
            observer,
        ),
    );

    let mac_id = by_mac.id;
    let fqdn_id = by_fqdn.id;

    store.put_asset(by_mac)?;
    store.put_asset(by_fqdn)?;

    println!("Before merge:");
    println!("  by-mac  → {}", mac_id.short());
    println!("  by-fqdn → {}", fqdn_id.short());
    println!("  asset_count = {}", store.stats()?.asset_count);

    let merged = store.merge_identities(&mac_id, &fqdn_id)?;

    println!();
    println!("After merge:");
    println!("  merged id   = {}", merged.id.short());
    println!("  primary     = {}", merged.primary_identity.label());
    let aliases: Vec<String> = merged.aliases.iter().map(|k| k.label()).collect();
    println!("  aliases     = {}", aliases.join(", "));
    println!("  sightings   = {}", merged.provenance.len());
    println!("  asset_count = {}", store.stats()?.asset_count);

    let from_mac = store.asset_by_identity(&IdentityKey::Mac {
        address: "00:1b:21:3c:4d:5e".into(),
    })?;
    let from_fqdn = store.asset_by_identity(&IdentityKey::Fqdn {
        name: "web-01.example.com".into(),
    })?;
    println!();
    println!("Lookup by MAC  resolves to: {}", from_mac.unwrap().id.short());
    println!("Lookup by FQDN resolves to: {}", from_fqdn.unwrap().id.short());
    Ok(())
}

// ═════════════════════════════════════════════════════════════════
// Entry point
// ═════════════════════════════════════════════════════════════════

fn main() -> ExitCode {
    let cli = Cli::parse();

    // Initialise tracing using the verbose/quiet flags.
    let level = cli.globals.log_level().as_str();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level)),
        )
        .init();

    // Start the elapsed timer if --elapsed was set.
    let _timer = Timer::start_if(cli.globals.elapsed);

    let result = match cli.command {
        TopCommand::Asset(cmd) => match cmd {
            AssetCmd::Get { id } => run_asset_get(id),
            AssetCmd::List { category, name, limit } => run_asset_list(category, name, limit),
            AssetCmd::Lookup { kind, value } => run_asset_lookup(kind, value),
        },
        TopCommand::Relationship(cmd) => match cmd {
            RelationshipCmd::List { kind, value, direction } => {
                run_relationship_list(kind, value, direction)
            }
            RelationshipCmd::Traverse { kind, value, depth } => {
                run_relationship_traverse(kind, value, depth)
            }
        },
        TopCommand::Store(cmd) => match cmd {
            StoreCmd::Stats => run_store_stats(),
            StoreCmd::Merge { primary, secondary } => run_store_merge(primary, secondary),
        },
        TopCommand::Demo(cmd) => match cmd {
            DemoCmd::Run => run_demo_run(),
            DemoCmd::Merge => run_demo_merge(),
        },
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {}", e);
            ExitCode::FAILURE
        }
    }
}
