//! Loader-agnostic public Java Modder API (`dev.kiseki.api.*`) and internal FFM runtime bridge
//! (`dev.kiseki.internal.*`).
//!
//! Every loader mod crate (`mods/kiseki-mc-neoforge-26-4`, and future `mods/kiseki-mc-fabric-26-4`)
//! depends on this crate so downstream Java Modders program against one identical, stable
//! `dev.kiseki.api.KisekiApi` contract regardless of mod loader.

pub mod billboard;
pub mod config;
pub mod demo;
pub mod events;
pub mod mesh3d;
pub mod spells;
pub mod version;
pub mod watcher;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};

pub use kiseki_mc_core::{SimEvent, Vec3, mc_tick_to_sim_time};

use kiseki_mc_core::{
    AnalyticSolid, BindingKind, CameraSnapshot, CastControlOp, CastId, CastSpec, ClientScheduler,
    DimensionId, EntitySnapshot, EntityVolume, HitPolicy, PlayerId, PlayerObserver,
    ServerScheduler, SpellId, SyncPacket,
};
use mocha_jvm::{NativeContext, mocha_class, mocha_class_impl, mocha_native, mocha_shared};

static SERVER: OnceLock<Mutex<ServerScheduler>> = OnceLock::new();
static CLIENT: OnceLock<Mutex<ClientScheduler>> = OnceLock::new();
static MOD_CONFIG: OnceLock<Mutex<config::KisekiModConfig>> = OnceLock::new();
static DIMENSION_IDS: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
static OUTBOUND_PACKETS: OnceLock<Mutex<HashMap<u32, VecDeque<Vec<u8>>>>> = OnceLock::new();
static SYNCED_VOXEL_SECTIONS: OnceLock<Mutex<HashSet<(u32, i32, i32, i32)>>> = OnceLock::new();
static CAST_PATTERN_NAMES: OnceLock<Mutex<HashMap<i64, String>>> = OnceLock::new();
static PATTERN_DAMAGES: OnceLock<Mutex<HashMap<String, f32>>> = OnceLock::new();
static EXTRA_HOST_BINDINGS: OnceLock<Mutex<Vec<(BindingKind, String, f64)>>> = OnceLock::new();
static EXTRA_TAG_SNAPSHOTS: OnceLock<Mutex<Vec<EntitySnapshot>>> = OnceLock::new();
static ALLY_PAIRS: OnceLock<Mutex<Vec<(i32, i32)>>> = OnceLock::new();
static ACTIVE_CASTERS_SCRATCH: OnceLock<Mutex<Vec<i32>>> = OnceLock::new();
static ANCHOR_SLOTS: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();

fn anchor_slots() -> &'static Mutex<HashMap<String, u32>> {
    ANCHOR_SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cast_pattern_names() -> &'static Mutex<HashMap<i64, String>> {
    CAST_PATTERN_NAMES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pattern_damages() -> &'static Mutex<HashMap<String, f32>> {
    PATTERN_DAMAGES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn extra_host_bindings() -> &'static Mutex<Vec<(BindingKind, String, f64)>> {
    EXTRA_HOST_BINDINGS.get_or_init(|| Mutex::new(Vec::new()))
}

pub(crate) fn extra_tag_snapshots() -> &'static Mutex<Vec<EntitySnapshot>> {
    EXTRA_TAG_SNAPSHOTS.get_or_init(|| Mutex::new(Vec::new()))
}

fn ally_pairs() -> &'static Mutex<Vec<(i32, i32)>> {
    ALLY_PAIRS.get_or_init(|| Mutex::new(Vec::new()))
}

fn active_casters_scratch() -> &'static Mutex<Vec<i32>> {
    ACTIVE_CASTERS_SCRATCH.get_or_init(|| Mutex::new(Vec::new()))
}

fn effective_host_bindings() -> kiseki_mc_core::HostBindings {
    let mut bindings = spells::studio_host_bindings();
    if let Ok(extra) = extra_host_bindings().lock() {
        for (kind, sym, val) in extra.iter() {
            bindings = bindings.bind(*kind, sym.clone(), *val);
        }
    }
    bindings
}

fn rebuild_and_apply_host_bindings() {
    let bindings = effective_host_bindings();
    if let Some(lock) = server_scheduler()
        && let Ok(mut server) = lock.lock()
    {
        server.set_host_bindings(bindings.clone());
    }
    if let Ok(mut client) = client_scheduler().lock() {
        client.set_host_bindings(bindings);
    }
}

fn dimension_ids() -> &'static Mutex<HashMap<String, u32>> {
    DIMENSION_IDS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn outbound_packets() -> &'static Mutex<HashMap<u32, VecDeque<Vec<u8>>>> {
    OUTBOUND_PACKETS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn synced_voxel_sections() -> &'static Mutex<HashSet<(u32, i32, i32, i32)>> {
    SYNCED_VOXEL_SECTIONS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Resolves a Minecraft `ResourceKey<Level>.toString()` key into a dense `DimensionId`
/// and ensures that dimension exists in `ServerScheduler`.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_resolve_dimension_id(dim_key: String) -> i32 {
    let id = {
        let Ok(mut map) = dimension_ids().lock() else {
            return 0;
        };
        if let Some(&existing) = map.get(&dim_key) {
            existing
        } else {
            let next = map.len() as u32;
            map.insert(dim_key, next);
            next
        }
    };
    if let Some(lock) = server_scheduler()
        && let Ok(mut server) = lock.lock()
    {
        server.ensure_dimension(DimensionId(id));
    }
    id as i32
}

fn enqueue_outbound_sync_packet(dim_id: DimensionId, packet: &SyncPacket) {
    let bytes = packet.encode();
    if let Ok(mut map) = outbound_packets().lock() {
        let queue = map.entry(dim_id.0).or_default();
        if queue.len() >= 256 {
            let _ = queue.pop_front();
        }
        queue.push_back(bytes);
    }
}

#[derive(Default)]
struct CombatTickScratch {
    core_entities: Vec<EntityVolume>,
    graze_entities: Vec<EntityVolume>,
    events: Vec<SimEvent>,
    bounds: [f64; 6],
    has_bounds: bool,
}

static COMBAT_SCRATCH: OnceLock<Mutex<CombatTickScratch>> = OnceLock::new();

fn combat_scratch() -> &'static Mutex<CombatTickScratch> {
    COMBAT_SCRATCH.get_or_init(|| Mutex::new(CombatTickScratch::default()))
}

/// Returns the current split runtime configuration (`config/kiseki-server.toml` & `config/kiseki-client.toml`).
pub fn mod_config() -> config::KisekiModConfig {
    MOD_CONFIG
        .get_or_init(|| {
            Mutex::new(config::load_or_create_split_config(
                &config::default_server_config_path(),
                &config::default_client_config_path(),
            ))
        })
        .lock()
        .map(|g| *g)
        .unwrap_or_default()
}

/// Reloads `config/kiseki-server.toml` and `config/kiseki-client.toml` from disk and applies live settings.
pub fn reload_runtime_config() -> config::KisekiModConfig {
    let loaded = config::load_or_create_split_config(
        &config::default_server_config_path(),
        &config::default_client_config_path(),
    );
    if let Ok(mut g) = MOD_CONFIG.get_or_init(|| Mutex::new(loaded)).lock() {
        *g = loaded;
    }
    KisekiSharedState::set_enabled(loaded.server.enabled);
    loaded
}

/// Validates, updates, applies, and persists a single key in its owning split config file.
pub fn set_runtime_config_key(key: &str, value: &str) -> Result<String, String> {
    let lock = MOD_CONFIG.get_or_init(|| {
        Mutex::new(config::load_or_create_split_config(
            &config::default_server_config_path(),
            &config::default_client_config_path(),
        ))
    });
    let mut cfg = lock.lock().map_err(|_| "config lock poisoned".to_string())?;
    let (scope, normalized) = config::set_config_key(&mut cfg, key, value)?;
    match scope {
        config::ConfigScope::Server => {
            config::save_server_config(&config::default_server_config_path(), cfg.server)?;
        }
        config::ConfigScope::Client => {
            config::save_client_config(&config::default_client_config_path(), cfg.client)?;
        }
    }
    KisekiSharedState::set_enabled(cfg.server.enabled);
    Ok(normalized)
}

/// Formats a compact CLI overview for `/kiseki info` (no arguments).
pub fn format_cli_overview() -> String {
    let ver = version::detected_version()
        .map(|v| v.raw.as_str())
        .unwrap_or("unknown");
    let casts = KisekiSharedState::server_active_casts();
    let gpu_segs = KisekiSharedState::client_gpu_segments();
    let watch_badge = if watcher::is_watching() {
        "\u{00a7}aON"
    } else {
        "\u{00a7}7OFF"
    };
    let mut list = spells::list_named_spells();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    let names = if list.is_empty() {
        "\u{00a7}7(none)".to_string()
    } else {
        list.iter()
            .map(|(n, c)| format!("\u{00a7}f{n}\u{00a7}7({c})"))
            .collect::<Vec<_>>()
            .join("\u{00a7}8, ")
    };
    let pkg_ver = env!("CARGO_PKG_VERSION");
    format!(
        "\u{00a7}b\u{2726} kiseki \u{00a7}7v{pkg_ver} (MC {ver}) \u{00a7}8\u{2502} \u{00a7}7watch {watch_badge}\n\
         \u{00a7}7  active \u{00a7}f{casts} cast(s) \u{00a7}8\u{00b7} \u{00a7}e{gpu_segs} \u{00a7}7gpu segs\n\
         \u{00a7}7  patterns ({}): {names}",
        list.len()
    )
}

/// Returns a sorted snapshot of registered pattern names for Brigadier Tab completion.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_pattern_name_count() -> i32 {
    spells::list_named_spells().len() as i32
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_pattern_name_at(index: i32) -> String {
    let mut list = spells::list_named_spells();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list.get(index as usize)
        .map(|(n, _)| n.clone())
        .unwrap_or_default()
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_config_key_count() -> i32 {
    config::CONFIG_KEYS.len() as i32
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_config_key_at(index: i32) -> String {
    config::CONFIG_KEYS
        .get(index as usize)
        .copied()
        .unwrap_or("")
        .to_string()
}

/// Polls one pending OS-native watcher notification message (`""` if none).
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_watch_poll_message() -> String {
    watcher::pop_watch_message().unwrap_or_default()
}

fn server_scheduler() -> Option<&'static Mutex<ServerScheduler>> {
    if let Some(s) = SERVER.get() {
        return Some(s);
    }
    let cfg = mod_config();
    let server_cfg = cfg.to_server_config()?;
    let mut server = ServerScheduler::new(server_cfg);
    server.set_host_bindings(spells::studio_host_bindings());
    let _ = SERVER.set(Mutex::new(server));
    SERVER.get()
}

fn client_scheduler() -> &'static Mutex<ClientScheduler> {
    CLIENT.get_or_init(|| {
        let cfg = mod_config();
        let mut client = ClientScheduler::new(cfg.to_client_budget());
        client.set_host_bindings(spells::studio_host_bindings());
        Mutex::new(client)
    })
}

// ---------------------------------------------------------------------------
// Internal off-heap shared state & FFM runtime entrypoints (dev.kiseki.internal.*)
// ---------------------------------------------------------------------------

/// Internal lock-free off-heap shared state readable from JVM bytecode with zero JNI.
#[mocha_shared(class = "dev/kiseki/internal/KisekiSharedState")]
pub struct KisekiSharedState {
    pub enabled: bool,
    pub server_tick: i64,
    pub overworld_epoch: i64,
    pub server_active_casts: i32,
    pub client_gpu_segments: i32,
    pub client_active_casts: i32,
}

/// Initializes the shared Kiseki runtime from a loader entrypoint (e.g. `"neoforge"` or `"fabric"`).
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_on_loader_init(ctx: &mut NativeContext, loader_name: String) {
    let mc_ver = version::init_detected_version(ctx);
    let cfg = mod_config();

    if let Some(lock) = server_scheduler()
        && let Ok(mut server) = lock.lock()
    {
        server.ensure_dimension(DimensionId(0));
    }
    let _ = client_scheduler();

    // Register built-in fallback demo in-memory; data packs (`data/<ns>/kiseki/patterns/*.dmk`)
    // are loaded automatically via Minecraft's ResourceManager on server start & `/reload`.
    let _ = register_named_dmk_spell(demo::DEMO_SPELL_NAME, demo::DEMO_SPELL_DMK);
    let _ = register_named_dmk_spell("demo", demo::DEMO_SPELL_DMK);

    KisekiSharedState::set_enabled(cfg.server.enabled);

    eprintln!(
        "[kiseki-mc] initialized on {loader_name} (mc={}, supported_26_4+={}, enabled={}, max_gpu_segments={})",
        mc_ver.raw,
        mc_ver.is_supported_26_4_plus(),
        cfg.server.enabled,
        cfg.client.max_gpu_segments,
    );
}

/// Advances `dim_id` server state by one tick, flushing staged voxel deltas once,
/// GC'ing expired casts, and queueing clock/expiration packets for that dimension.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_advance_dimension_tick(dim_id: i32) -> i64 {
    let dim = DimensionId(dim_id.max(0) as u32);
    let Some(lock) = server_scheduler() else {
        return -1;
    };
    let (epoch, casts, expired_packets, clock_pkt) = {
        let Ok(mut server) = lock.lock() else {
            return -1;
        };
        server.ensure_dimension(dim);
        match server.advance_tick(dim) {
            Ok((epoch, expired_packets)) => {
                let casts = server.active_cast_count(dim) as i32;
                let clock_pkt = server.clock_sync_packet(dim).ok();
                (epoch, casts, expired_packets, clock_pkt)
            }
            Err(err) => {
                eprintln!("[kiseki-mc] advance_dimension_tick({dim_id}) error: {err}");
                return -1;
            }
        }
    };

    if let Ok(mut scratch) = combat_scratch().lock() {
        let mut seen_ended = HashSet::new();
        for out in &expired_packets {
            if let kiseki_mc_core::SyncPacket::LeaveCast { cast_id } = out.packet
                && seen_ended.insert(cast_id.0)
            {
                scratch.events.push(SimEvent::CastEnded {
                    cast_id,
                    cancelled: false,
                });
            }
        }
    }

    if let Some(ref pkt) = clock_pkt {
        enqueue_outbound_sync_packet(dim, pkt);
    }
    for out in &expired_packets {
        enqueue_outbound_sync_packet(dim, &out.packet);
    }

    if dim.0 == 0 {
        KisekiSharedState::set_overworld_epoch(epoch as i64);
    }
    KisekiSharedState::set_server_active_casts(casts);
    epoch as i64
}

/// Advances Overworld (`DimensionId(0)`) server state by one tick.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_advance_overworld_tick() -> i64 {
    native_advance_dimension_tick(0)
}

static DATAPACK_DMK_MODULES: OnceLock<std::sync::RwLock<kiseki_mc_core::MemoryModuleResolver>> =
    OnceLock::new();

fn datapack_dmk_modules() -> &'static std::sync::RwLock<kiseki_mc_core::MemoryModuleResolver> {
    DATAPACK_DMK_MODULES.get_or_init(|| std::sync::RwLock::new(kiseki_mc_core::MemoryModuleResolver::new()))
}

/// Clears cached datapack `.dmk` library modules before a `/reload`.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_clear_datapack_libs() {
    if let Ok(mut guard) = datapack_dmk_modules().write() {
        *guard = kiseki_mc_core::MemoryModuleResolver::new();
    }
}

/// Registers a reusable `.dmk` library module from `data/<ns>/kiseki/lib/<path>.dmk`.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_register_datapack_lib(namespace: String, path: String, bytes: Vec<u8>) -> bool {
    let Ok(source) = String::from_utf8(bytes) else {
        eprintln!("[kiseki-mc] invalid UTF-8 in library data/{namespace}/{path}");
        return false;
    };
    let module_key = format!("{namespace}/{path}");
    if let Ok(mut guard) = datapack_dmk_modules().write() {
        guard.insert(module_key, source);
        return true;
    }
    false
}

/// Registers (or hot-replaces) a named `.dmk` spell on both server and client registries.
pub fn register_named_dmk_spell(name: &str, dmk_source: &str) -> Result<(SpellId, usize), String> {
    register_named_dmk_spell_inner(name, dmk_source, None)
}

/// Registers (or hot-replaces) a named `.dmk` spell with relative module resolution.
pub fn register_named_dmk_spell_with_resolver(
    name: &str,
    dmk_source: &str,
    current_path: &str,
    resolver: std::sync::Arc<kiseki_mc_core::MemoryModuleResolver>,
) -> Result<(SpellId, usize), String> {
    register_named_dmk_spell_inner(name, dmk_source, Some((current_path, resolver)))
}

fn register_named_dmk_spell_inner(
    name: &str,
    dmk_source: &str,
    module_ctx: Option<(&str, std::sync::Arc<kiseki_mc_core::MemoryModuleResolver>)>,
) -> Result<(SpellId, usize), String> {
    let docs = spells::parse_import_doc_comments(dmk_source);
    let id = spells::lookup_named_spell(name)
        .unwrap_or_else(|| spells::upsert_named_spell_id(name, 0, docs.clone()));

    let (count, asset_symbols) = {
        let Some(lock) = server_scheduler() else {
            return Err("server scheduler unavailable".to_string());
        };
        let Ok(mut server) = lock.lock() else {
            return Err("server scheduler lock poisoned".to_string());
        };
        let asset = match &module_ctx {
            Some((current_path, resolver)) => server
                .spells_mut()
                .register_dmk_with_resolver(id, dmk_source, current_path, std::sync::Arc::clone(resolver))
                .map_err(|e| e.to_string())?,
            None => server
                .spells_mut()
                .register_dmk(id, dmk_source)
                .map_err(|e| e.to_string())?,
        };
        let syms: Vec<String> = asset
            .manifest
            .bindings
            .iter()
            .filter(|e| e.kind == BindingKind::Asset)
            .map(|e| e.symbol.clone())
            .collect();
        (asset.instance_count, syms)
    };

    // Auto-bind any custom `import asset { <sym> }` symbols deterministically so server & client
    // agree on the same `asset_id` without requiring Java boilerplate or server resource packs.
    let current_bindings = effective_host_bindings();
    for sym in asset_symbols {
        if current_bindings.resolve(BindingKind::Asset, &sym).is_none() {
            let det_id = spells::deterministic_asset_id(&sym);
            native_bind_host_symbol(0, sym, f64::from(det_id));
        }
    }

    if let Ok(mut client) = client_scheduler().lock() {
        match &module_ctx {
            Some((current_path, resolver)) => {
                client
                    .spells_mut()
                    .register_dmk_with_resolver(
                        id,
                        dmk_source,
                        current_path,
                        std::sync::Arc::clone(resolver),
                    )
                    .map_err(|e| e.to_string())?;
            }
            None => {
                client
                    .spells_mut()
                    .register_dmk(id, dmk_source)
                    .map_err(|e| e.to_string())?;
            }
        }
    }

    spells::upsert_named_spell_id(name, count, docs);
    Ok((id, count))
}

/// Formats complete binding & execution diagnostics for `/kiseki info <name>`.
pub fn spell_info_summary(name: &str) -> Result<String, String> {
    let Some(spell_id) = spells::lookup_named_spell(name) else {
        return Err(format!(
            "pattern '{name}' not found (run /kiseki info to list loaded patterns)"
        ));
    };
    let Some(lock) = server_scheduler() else {
        return Err("server scheduler unavailable".to_string());
    };
    let Ok(server) = lock.lock() else {
        return Err("server scheduler lock poisoned".to_string());
    };
    let Ok(asset) = server.spells().get(spell_id) else {
        return Err(format!("pattern '{name}' metadata unavailable"));
    };
    let docs = spells::lookup_spell_binding_docs(name);
    let bindings = effective_host_bindings();
    Ok(spells::format_spell_info(name, asset, &bindings, &docs))
}

/// Registers a `.dmk` pattern loaded from a Minecraft data pack (`data/<ns>/kiseki/patterns/<stem>.dmk`).
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_register_datapack_dmk(namespace: String, path: String, bytes: Vec<u8>) -> bool {
    let Ok(source) = String::from_utf8(bytes) else {
        eprintln!("[kiseki-mc] invalid UTF-8 in data/{namespace}/{path}");
        return false;
    };
    let module_key = format!("{namespace}/{path}");
    let resolver_snap = {
        if let Ok(mut guard) = datapack_dmk_modules().write() {
            guard.insert(module_key.clone(), source.clone());
            std::sync::Arc::new(guard.clone())
        } else {
            std::sync::Arc::new(kiseki_mc_core::MemoryModuleResolver::new())
        }
    };
    let stem = path
        .strip_prefix("kiseki/patterns/")
        .unwrap_or(&path);
    let stem = stem
        .strip_suffix(".dmk")
        .or_else(|| stem.strip_suffix(".DMK"))
        .unwrap_or(stem);
    let full_id = format!("{namespace}:{stem}");
    match register_named_dmk_spell_with_resolver(&full_id, &source, &module_key, resolver_snap.clone()) {
        Ok(_) => {
            if namespace == "kiseki" && stem == "demo" {
                let _ = register_named_dmk_spell_with_resolver(
                    "demo",
                    &source,
                    &module_key,
                    resolver_snap,
                );
            }
            true
        }
        Err(err) => {
            eprintln!("[kiseki-mc] failed to compile data/{namespace}/{path}: {err}");
            false
        }
    }
}

/// Registers a Wavefront `.obj` 3D bullet mesh from raw UTF-8 bytes read out of a Minecraft resource pack.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_register_mesh_obj_bytes(symbol: String, bytes: Vec<u8>, directional: bool) -> i32 {
    let Ok(source) = String::from_utf8(bytes) else {
        eprintln!("[kiseki-mc] invalid UTF-8 in OBJ resource for '{symbol}'");
        return -1;
    };
    native_register_mesh_obj(symbol, source, directional)
}

/// Extracts the logical asset symbol stem from a resource-pack path (`kiseki/assets/<stem>.<ext>`).
fn resource_pack_asset_stem<'a>(path: &'a str, suffix: &str) -> Option<&'a str> {
    let rel = path.strip_prefix("kiseki/assets/").unwrap_or(path);
    let stem = rel
        .strip_suffix(suffix)
        .or_else(|| rel.strip_suffix(&suffix.to_ascii_uppercase()))?;
    let leaf = stem.rsplit('/').next().unwrap_or(stem);
    (!leaf.is_empty()).then_some(leaf)
}

/// Registers a File-as-Asset `.obj` mesh from `assets/<ns>/kiseki/assets/<stem>.obj` at its
/// deterministic `asset_id`, returning the bound `asset_id` (`-1` on error).
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_register_resource_pack_obj(path: String, bytes: Vec<u8>) -> i32 {
    let Some(stem) = resource_pack_asset_stem(&path, ".obj") else {
        return -1;
    };
    let Ok(source) = String::from_utf8(bytes) else {
        eprintln!("[kiseki-mc] invalid UTF-8 in resource pack OBJ '{path}'");
        return -1;
    };
    let atlas_id = spells::deterministic_asset_id(stem);
    match mesh3d::register_custom_mesh_obj_at(atlas_id, &source, true) {
        Ok(id) => {
            native_bind_host_symbol(0, stem.to_string(), f64::from(id));
            i32::from(id)
        }
        Err(err) => {
            eprintln!("[kiseki-mc] resource pack OBJ '{path}' error: {err}");
            -1
        }
    }
}

/// Prepares the deterministic `asset_id` slot for a File-as-Asset `.png` texture from
/// `assets/<ns>/kiseki/assets/<stem>[.quad|.sphere].png`:
/// - If a matching `<stem>.obj` was loaded, attaches the `.png` to that 3D mesh.
/// - `<stem>.quad.png`: 3D world-oriented spinning quad plane (magic circles, seals, shields).
/// - `<stem>.sphere.png`: 3D UV-mapped sphere (planets, globes).
/// - `<stem>.png` (default): camera-facing textured billboard quad (2D sprites, fake moon).
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_bind_resource_pack_texture_slot(path: String) -> i32 {
    let Some(raw_stem) = resource_pack_asset_stem(&path, ".png") else {
        return -1;
    };
    let (stem, kind, directional, style, spin_rate) =
        if let Some(s) = raw_stem.strip_suffix(".quad") {
            (s, mesh3d::MeshKind::Quad, true, 3.0_f32, 0.0_f32)
        } else if let Some(s) = raw_stem.strip_suffix(".sphere") {
            (s, mesh3d::MeshKind::Sphere, false, 0.0_f32, 0.0_f32)
        } else {
            (raw_stem, mesh3d::MeshKind::Quad, false, 2.0_f32, 0.0_f32)
        };
    if stem.is_empty() {
        return -1;
    }
    let atlas_id = spells::deterministic_asset_id(stem);
    if mesh3d::bind_builtin_mesh_if_missing(atlas_id, kind, directional) {
        mesh3d::set_custom_material(
            atlas_id,
            mesh3d::CustomMaterialSpec {
                core_scale: 1.0,
                shell_scale: 1.0,
                style,
                spin_rate,
            },
        );
    }
    native_bind_host_symbol(0, stem.to_string(), f64::from(atlas_id));
    i32::from(atlas_id)
}

/// Converts Minecraft entity look angles (`mc_yaw_deg` = `yRot`, `mc_pitch_deg` = `xRot`)
/// into Kiseki canonical `(yaw_rad, pitch_rad)` where local `+X` aims along the look direction.
#[inline]
pub fn mc_look_deg_to_kiseki_pose(mc_yaw_deg: f32, mc_pitch_deg: f32) -> (f32, f32) {
    let yaw_rad = -(mc_yaw_deg + 90.0).to_radians();
    let pitch_rad = -mc_pitch_deg.to_radians();
    (yaw_rad, pitch_rad)
}

/// Casts any named spell at `(ox, oy, oz)` oriented along Minecraft `(mc_yaw_deg, mc_pitch_deg)`
/// with optional `caster_entity_id` (`-1` if none).
/// Casts any named spell in `dim_id` at `(ox, oy, oz)` oriented along Minecraft
/// `(mc_yaw_deg, mc_pitch_deg)` on the server and queues/syncs packets for that dimension.
#[allow(clippy::too_many_arguments)]
pub fn cast_named_at_local_in_dim(
    dim_id: i32,
    name: &str,
    ox: f64,
    oy: f64,
    oz: f64,
    mc_yaw_deg: f32,
    mc_pitch_deg: f32,
    visibility_range: f32,
    collidable: bool,
    caster_entity_id: i32,
) -> Result<(CastId, usize), String> {
    let Some(spell_id) = spells::lookup_named_spell(name) else {
        return Err(format!(
            "pattern '{name}' not found (place .dmk under data/<namespace>/kiseki/patterns/ and run /reload)"
        ));
    };

    let (yaw_rad, pitch_rad) = mc_look_deg_to_kiseki_pose(mc_yaw_deg, mc_pitch_deg);
    let dim = DimensionId(dim_id.max(0) as u32);

    let Some(lock) = server_scheduler() else {
        return Err("server scheduler unavailable".to_string());
    };
    let (cast_id, reg_pkt, packets, clock_pkt) = {
        let Ok(mut server) = lock.lock() else {
            return Err("server scheduler lock poisoned".to_string());
        };
        server.ensure_dimension(dim);
        let cast_id = server
            .cast_spell(CastSpec {
                dim_id: dim,
                spell_id,
                origin: Vec3::new(ox, oy, oz),
                yaw_rad,
                pitch_rad,
                visibility_range,
                collidable,
                caster_entity_id,
            })
            .map_err(|e| match e {
                kiseki_mc_core::BridgeError::MissingBindings { summary, .. } => format!(
                    "missing bindings -> {summary}. Run '/kiseki info {name}' for details."
                ),
                other => other.to_string(),
            })?;
        let reg_pkt = server.spell_register_packet(spell_id).ok();
        let observer = PlayerObserver {
            player_id: PlayerId(1),
            position: Vec3::new(ox, oy, oz),
            view_distance: f64::from(visibility_range),
        };
        let packets = server
            .sync_player_aoi(dim, &[observer])
            .map_err(|e| e.to_string())?;
        let clock_pkt = server.clock_sync_packet(dim).ok();
        KisekiSharedState::set_server_active_casts(server.active_cast_count(dim) as i32);
        (cast_id, reg_pkt, packets, clock_pkt)
    };

    if let Ok(mut names) = cast_pattern_names().lock() {
        names.insert(cast_id.0 as i64, name.to_owned());
    }

    if let Some(ref pkt) = clock_pkt {
        enqueue_outbound_sync_packet(dim, pkt);
    }
    if let Some(ref pkt) = reg_pkt {
        enqueue_outbound_sync_packet(dim, pkt);
    }
    for out in &packets {
        enqueue_outbound_sync_packet(dim, &out.packet);
    }

    let mut gpu_segs = 0usize;
    if let Ok(mut client) = client_scheduler().lock() {
        if let Some(pkt) = clock_pkt {
            client.apply_packet(pkt).map_err(|e| e.to_string())?;
        }
        for out in packets {
            client.apply_packet(out.packet).map_err(|e| match e {
                kiseki_mc_core::BridgeError::MissingBindings { summary, .. } => format!(
                    "missing bindings -> {summary}. Run '/kiseki info {name}' for details."
                ),
                other => other.to_string(),
            })?;
        }
        gpu_segs = client.gpu_segments_used();
        KisekiSharedState::set_client_gpu_segments(gpu_segs as i32);
        KisekiSharedState::set_client_active_casts(client.subscribed_cast_count() as i32);
    }

    Ok((cast_id, gpu_segs))
}

#[allow(clippy::too_many_arguments)]
pub fn cast_named_at_local_with_caster(
    name: &str,
    ox: f64,
    oy: f64,
    oz: f64,
    mc_yaw_deg: f32,
    mc_pitch_deg: f32,
    visibility_range: f32,
    collidable: bool,
    caster_entity_id: i32,
) -> Result<(CastId, usize), String> {
    cast_named_at_local_in_dim(
        0,
        name,
        ox,
        oy,
        oz,
        mc_yaw_deg,
        mc_pitch_deg,
        visibility_range,
        collidable,
        caster_entity_id,
    )
}

/// Casts any named spell at `(ox, oy, oz)` oriented along Minecraft `(mc_yaw_deg, mc_pitch_deg)`
/// on the server and syncs immediately for local rendering.
#[allow(clippy::too_many_arguments)]
pub fn cast_named_at_local_directed(
    name: &str,
    ox: f64,
    oy: f64,
    oz: f64,
    mc_yaw_deg: f32,
    mc_pitch_deg: f32,
    visibility_range: f32,
    collidable: bool,
) -> Result<(CastId, usize), String> {
    cast_named_at_local_with_caster(
        name,
        ox,
        oy,
        oz,
        mc_yaw_deg,
        mc_pitch_deg,
        visibility_range,
        collidable,
        -1,
    )
}

/// Casts any named spell at `(ox, oy, oz)` with default orientation.
pub fn cast_named_at_local(
    name: &str,
    ox: f64,
    oy: f64,
    oz: f64,
    visibility_range: f32,
    collidable: bool,
) -> Result<(CastId, usize), String> {
    cast_named_at_local_directed(name, ox, oy, oz, -90.0, 0.0, visibility_range, collidable)
}

/// Casts the built-in `demo` spell at `(ox, oy, oz)`.
pub fn cast_demo_at_local(ox: f64, oy: f64, oz: f64) -> Result<(CastId, usize), String> {
    cast_named_at_local(demo::DEMO_SPELL_NAME, ox, oy, oz, 256.0, true)
}

/// Clears all active casts across all loaded dimensions on both server and client schedulers.
pub fn clear_all_casts_local() -> usize {
    let mut cleared = 0usize;
    let dim_ids: Vec<u32> = dimension_ids()
        .lock()
        .map(|m| m.values().copied().collect())
        .unwrap_or_else(|_| vec![0]);
    if let Some(lock) = server_scheduler()
        && let Ok(mut server) = lock.lock()
    {
        for raw_id in dim_ids.iter().copied().chain(std::iter::once(0)) {
            let dim = DimensionId(raw_id);
            cleared += server.active_cast_count(dim);
            server.unload_dimension(dim);
            server.ensure_dimension(dim);
        }
        KisekiSharedState::set_server_active_casts(0);
    }
    if let Ok(mut names) = cast_pattern_names().lock() {
        names.clear();
    }
    if let Ok(mut client) = client_scheduler().lock() {
        client.clear_all_casts();
        KisekiSharedState::set_client_gpu_segments(0);
        KisekiSharedState::set_client_active_casts(0);
    }
    cleared
}

/// Builds a concise status summary for `/kiseki status`.
pub fn status_summary() -> String {
    let mc_ver = version::detected_version()
        .map(|v| v.raw.as_str())
        .unwrap_or("unknown");
    let enabled = KisekiSharedState::enabled();
    let casts = KisekiSharedState::server_active_casts();
    let gpu_segs = KisekiSharedState::client_gpu_segments();
    let epoch = KisekiSharedState::overworld_epoch();
    let spell_count = spells::list_named_spells().len();
    format!(
        "[Kiseki] MC {mc_ver} | enabled={enabled} | spells={spell_count} | active_casts={casts} | gpu_segments={gpu_segs} | world_epoch={epoch}"
    )
}

/// Formats all registered spell names and instance counts for `/kiseki list`.
pub fn format_spell_list() -> String {
    let list = spells::list_named_spells();
    if list.is_empty() {
        return "[Kiseki] No patterns registered. Place .dmk files under data/<namespace>/kiseki/patterns/ and run /reload".to_string();
    }
    let items: Vec<String> = list
        .into_iter()
        .map(|(name, count)| format!("{name} ({count})"))
        .collect();
    format!("[Kiseki] Registered spells: {}", items.join(", "))
}

/// Runs `f` with a shared reference to the client scheduler.
pub fn with_client_scheduler<R>(f: impl FnOnce(&ClientScheduler) -> R) -> Option<R> {
    let client = client_scheduler().lock().ok()?;
    Some(f(&client))
}

/// Runs `f` with a mutable reference to the client scheduler (advances smooth render clock).
pub fn with_client_scheduler_mut<R>(f: impl FnOnce(&mut ClientScheduler) -> R) -> Option<R> {
    let mut client = client_scheduler().lock().ok()?;
    Some(f(&mut client))
}

/// Prepares the combat scratch for `dim_id` this tick and returns `true` if any collidable casts
/// have active world bounds requiring entity & voxel sampling.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_prepare_combat_tick(dim_id: i32) -> bool {
    let dim = DimensionId(dim_id.max(0) as u32);
    let bounds = server_scheduler()
        .and_then(|l| l.lock().ok())
        .and_then(|s| s.active_collidable_bounds(dim));
    let Ok(mut scratch) = combat_scratch().lock() else {
        return false;
    };
    scratch.core_entities.clear();
    scratch.graze_entities.clear();
    scratch.events.clear();
    if let Some(b) = bounds {
        scratch.bounds = [
            b.min().x,
            b.min().y,
            b.min().z,
            b.max().x,
            b.max().y,
            b.max().z,
        ];
        scratch.has_bounds = true;
        true
    } else {
        scratch.has_bounds = false;
        false
    }
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_combat_bound(idx: i32) -> f64 {
    combat_scratch()
        .lock()
        .ok()
        .and_then(|s| s.bounds.get(idx as usize).copied())
        .unwrap_or(0.0)
}

/// Pushes a sampled Minecraft `LivingEntity` into the current tick's continuous collision batch.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
#[allow(clippy::too_many_arguments)]
pub fn native_push_combat_entity(
    entity_id: i32,
    is_player: bool,
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
    bb_width: f32,
    bb_height: f32,
) {
    let cfg = mod_config();
    let Ok(mut scratch) = combat_scratch().lock() else {
        return;
    };
    let center = Vec3::new(x, y + f64::from(bb_height) * 0.55, z);
    let vel = Vec3::new(vx * 20.0, vy * 20.0, vz * 20.0);
    let core_r = if is_player {
        cfg.server.player_hitbox_radius
    } else {
        (f64::from(bb_width.max(bb_height)) * 0.45).clamp(0.25, 4.0)
    };
    scratch.core_entities.push(EntityVolume {
        entity_id: entity_id as u64,
        tag_bits: 0,
        collision_group: 0xFFFF_FFFF,
        collision_mask: 0xFFFF_FFFF,
        position: center,
        velocity: vel,
        shape: AnalyticSolid::Sphere {
            center: Vec3::ZERO,
            radius: core_r,
        },
    });
    if is_player {
        scratch.graze_entities.push(EntityVolume {
            entity_id: entity_id as u64,
            tag_bits: 0,
            collision_group: 0xFFFF_FFFF,
            collision_mask: 0xFFFF_FFFF,
            position: center,
            velocity: vel,
            shape: AnalyticSolid::Sphere {
                center: Vec3::ZERO,
                radius: cfg.server.player_graze_radius,
            },
        });
    }
}

/// Runs server-authoritative triggers (`on time`, `homing`, `enter`/`exit`, `on wall_hit: reflect`)
/// followed by continuous-time hit, graze, and wall-impact queries over `dim_id`'s tick window.
/// Enqueues any trigger `SyncPacket::CastControl` deltas for broadcast and returns total queued `SimEvent`s.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_run_combat_queries(dim_id: i32) -> i32 {
    let dim = DimensionId(dim_id.max(0) as u32);
    let cfg = mod_config();
    let Some(server_lock) = server_scheduler() else {
        return 0;
    };
    let Ok(mut scratch) = combat_scratch().lock() else {
        return 0;
    };
    let Ok(mut server) = server_lock.lock() else {
        return 0;
    };
    let Some(window) = server.current_tick_window(dim) else {
        return scratch.events.len() as i32;
    };

    // Build authoritative EntitySnapshots for server-side `homing` / `on enter` / `on exit`.
    let mut snapshots = Vec::with_capacity(
        scratch.core_entities.len() + scratch.graze_entities.len(),
    );
    for e in &scratch.core_entities {
        snapshots.push(
            EntitySnapshot::new("living", e.position, e.velocity)
                .with_id_and_bits(e.entity_id, 0),
        );
    }
    for p in &scratch.graze_entities {
        snapshots.push(
            EntitySnapshot::new("player", p.position, p.velocity)
                .with_id_and_bits(p.entity_id, 0),
        );
    }
    if let Ok(extra) = extra_tag_snapshots().lock() {
        snapshots.extend(extra.iter().cloned());
    }

    let allies: Vec<(i32, i32)> = ally_pairs()
        .lock()
        .ok()
        .map(|v| v.clone())
        .unwrap_or_default();

    match server.step_triggers_with_allies(dim, &snapshots, &allies, window) {
        Ok(trigger_packets) => {
            for pkt in &trigger_packets {
                enqueue_outbound_sync_packet(dim, pkt);
            }
        }
        Err(err) => {
            eprintln!("[kiseki-mc] step_triggers({dim_id}) error: {err}");
        }
    }

    match server.query_combat_events_with_allies(
        dim,
        &scratch.core_entities,
        &scratch.graze_entities,
        &allies,
        window,
        cfg.server.friendly_fire,
    ) {
        Ok(mut combat_events) => {
            scratch.events.append(&mut combat_events);
        }
        Err(err) => {
            eprintln!("[kiseki-mc] query_combat_events({dim_id}) error: {err}");
        }
    }
    scratch.events.len() as i32
}

/// Allocates (or returns) a deterministic `AnchorId` slot for `symbol` and binds it in `HostBindings`.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_bind_anchor_slot(symbol: String) -> i32 {
    let slot = {
        let Ok(mut map) = anchor_slots().lock() else {
            return -1;
        };
        if let Some(&existing) = map.get(&symbol) {
            existing
        } else {
            let next = map.len() as u32;
            map.insert(symbol.clone(), next);
            next
        }
    };
    native_bind_host_symbol(3, symbol, f64::from(slot));
    slot as i32
}

/// Updates a dynamic world-space anchor pose on `cast_id` and broadcasts `CastControlOp::AnchorUpdate`.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
#[allow(clippy::too_many_arguments)]
pub fn native_update_cast_anchor(
    dim_id: i32,
    cast_id: i64,
    anchor_id: i32,
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
) {
    if cast_id < 0 || anchor_id < 0 {
        return;
    }
    let dim = DimensionId(dim_id.max(0) as u32);
    let Some(lock) = server_scheduler() else {
        return;
    };
    let pkt = {
        let Ok(mut server) = lock.lock() else {
            return;
        };
        server
            .update_anchor(
                dim,
                CastId(cast_id as u64),
                anchor_id as u32,
                Vec3::new(x, y, z),
                Vec3::new(vx * 20.0, vy * 20.0, vz * 20.0),
            )
            .ok()
            .flatten()
    };
    if let Some(p) = pkt {
        enqueue_outbound_sync_packet(dim, &p);
    }
}

/// Updates a dynamic world-space anchor pose including live Minecraft look angles `(mc_yaw_deg, mc_pitch_deg)`.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
#[allow(clippy::too_many_arguments)]
pub fn native_update_cast_anchor_pose(
    dim_id: i32,
    cast_id: i64,
    anchor_id: i32,
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
    mc_yaw_deg: f32,
    mc_pitch_deg: f32,
) {
    if cast_id < 0 || anchor_id < 0 {
        return;
    }
    let dim = DimensionId(dim_id.max(0) as u32);
    let Some(lock) = server_scheduler() else {
        return;
    };
    let (yaw_rad, pitch_rad) = mc_look_deg_to_kiseki_pose(mc_yaw_deg, mc_pitch_deg);
    let pkt = {
        let Ok(mut server) = lock.lock() else {
            return;
        };
        server
            .update_anchor_pose(
                dim,
                CastId(cast_id as u64),
                anchor_id as u32,
                Vec3::new(x, y, z),
                Vec3::new(vx * 20.0, vy * 20.0, vz * 20.0),
                yaw_rad,
                pitch_rad,
            )
            .ok()
            .flatten()
    };
    if let Some(p) = pkt {
        enqueue_outbound_sync_packet(dim, &p);
    }
}

/// Registers a Wavefront `.obj` 3D bullet mesh under `symbol`, binds `import asset { <symbol> }`,
/// and returns the allocated `assetId` (`-1` on parse error).
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_register_mesh_obj(symbol: String, obj_source: String, directional: bool) -> i32 {
    match mesh3d::register_custom_mesh_obj(&obj_source, directional) {
        Ok(atlas_id) => {
            native_bind_host_symbol(0, symbol, f64::from(atlas_id));
            i32::from(atlas_id)
        }
        Err(err) => {
            eprintln!("[kiseki-mc] register_mesh_obj({symbol}) error: {err}");
            -1
        }
    }
}

/// Associates `asset_id` with a JVM-registered custom textured/shader pass (`pass_id`).
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_set_mesh_custom_pass(asset_id: i32, pass_id: i32) {
    mesh3d::set_custom_pass(asset_id as i16, pass_id);
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_clear_mesh_custom_passes() {
    mesh3d::clear_custom_passes();
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_on_client_level_unload() {
    if let Ok(mut client) = client_scheduler().lock() {
        client.clear_all_casts();
    }
    KisekiSharedState::set_client_active_casts(0);
}

/// Registers custom visual material overrides for an `assetId` (and optionally binds a material symbol).
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_register_mesh_material(
    asset_id: i32,
    core_scale: f32,
    shell_scale: f32,
    style_mode: i32,
    spin_rate: f32,
) {
    mesh3d::set_custom_material(
        asset_id as i16,
        mesh3d::CustomMaterialSpec {
            core_scale,
            shell_scale,
            style: mesh3d::style_mode_to_float(style_mode),
            spin_rate,
        },
    );
}

/// Claims an unsynced `16x16x16` chunk section `(dim_id, cx, cy, cz)` for initial voxel population.
/// Returns `true` the first time a section is visited, and `false` if already synced.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_claim_voxel_section(dim_id: i32, cx: i32, cy: i32, cz: i32) -> bool {
    let Ok(mut set) = synced_voxel_sections().lock() else {
        return false;
    };
    set.insert((dim_id.max(0) as u32, cx, cy, cz))
}

/// Unloads a dimension's voxel section cache, outbound packets, and active server casts.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_unload_dimension(dim_id: i32) {
    let raw = dim_id.max(0) as u32;
    if let Ok(mut set) = synced_voxel_sections().lock() {
        set.retain(|&(d, _, _, _)| d != raw);
    }
    if let Ok(mut map) = outbound_packets().lock() {
        map.remove(&raw);
    }
    if let Some(lock) = server_scheduler()
        && let Ok(mut server) = lock.lock()
    {
        server.unload_dimension(DimensionId(raw));
    }
    if let Ok(mut client) = client_scheduler().lock() {
        client.clear_all_casts();
    }
    KisekiSharedState::set_client_active_casts(0);
}

/// Unified event kind tags for `native_event_kind(i)`:
/// `0` = `CastEnded`, `1` = `BulletHit`, `2` = `Graze`, `3` = `WallHit`.
pub const EVENT_KIND_CAST_ENDED: i32 = 0;
pub const EVENT_KIND_BULLET_HIT: i32 = 1;
pub const EVENT_KIND_GRAZE: i32 = 2;
pub const EVENT_KIND_WALL_HIT: i32 = 3;

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_event_count() -> i32 {
    combat_scratch()
        .lock()
        .ok()
        .map(|s| s.events.len() as i32)
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_event_kind(i: i32) -> i32 {
    combat_scratch()
        .lock()
        .ok()
        .and_then(|s| {
            s.events.get(i as usize).map(|ev| match ev {
                SimEvent::CastEnded { .. } => EVENT_KIND_CAST_ENDED,
                SimEvent::BulletHit(_) => EVENT_KIND_BULLET_HIT,
                SimEvent::Graze(_) => EVENT_KIND_GRAZE,
                SimEvent::WallHit(_) => EVENT_KIND_WALL_HIT,
            })
        })
        .unwrap_or(-1)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_event_cast_id(i: i32) -> i64 {
    combat_scratch()
        .lock()
        .ok()
        .and_then(|s| {
            s.events.get(i as usize).map(|ev| match ev {
                SimEvent::CastEnded { cast_id, .. } => cast_id.0 as i64,
                SimEvent::BulletHit(h) | SimEvent::Graze(h) => h.cast_id.0 as i64,
                SimEvent::WallHit(w) => w.cast_id.0 as i64,
            })
        })
        .unwrap_or(-1)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_event_unit_id(i: i32) -> i32 {
    combat_scratch()
        .lock()
        .ok()
        .and_then(|s| {
            s.events.get(i as usize).map(|ev| match ev {
                SimEvent::CastEnded { .. } => -1,
                SimEvent::BulletHit(h) | SimEvent::Graze(h) => h.contact.unit.0 as i32,
                SimEvent::WallHit(w) => w.unit_id as i32,
            })
        })
        .unwrap_or(-1)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_event_caster_id(i: i32) -> i32 {
    combat_scratch()
        .lock()
        .ok()
        .and_then(|s| {
            s.events.get(i as usize).map(|ev| match ev {
                SimEvent::CastEnded { .. } => -1,
                SimEvent::BulletHit(h) | SimEvent::Graze(h) => h.caster_entity_id,
                SimEvent::WallHit(w) => w.caster_entity_id,
            })
        })
        .unwrap_or(-1)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_event_target_id(i: i32) -> i32 {
    combat_scratch()
        .lock()
        .ok()
        .and_then(|s| {
            s.events.get(i as usize).map(|ev| match ev {
                SimEvent::BulletHit(h) | SimEvent::Graze(h) => h.contact.entity_id as i32,
                SimEvent::CastEnded { .. } | SimEvent::WallHit(_) => -1,
            })
        })
        .unwrap_or(-1)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_event_coord(i: i32, axis: i32) -> f64 {
    combat_scratch()
        .lock()
        .ok()
        .and_then(|s| {
            s.events.get(i as usize).map(|ev| {
                let pos = match ev {
                    SimEvent::CastEnded { .. } => Vec3::ZERO,
                    SimEvent::BulletHit(h) | SimEvent::Graze(h) => h.contact.position,
                    SimEvent::WallHit(w) => w.position,
                };
                match axis {
                    0 => pos.x,
                    1 => pos.y,
                    _ => pos.z,
                }
            })
        })
        .unwrap_or(0.0)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_event_flag(i: i32) -> bool {
    combat_scratch()
        .lock()
        .ok()
        .and_then(|s| {
            s.events.get(i as usize).map(|ev| match ev {
                SimEvent::CastEnded { cancelled, .. } => *cancelled,
                SimEvent::BulletHit(h) => h.contact.hit_policy == HitPolicy::Despawn,
                SimEvent::WallHit(_) => true,
                SimEvent::Graze(_) => false,
            })
        })
        .unwrap_or(false)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_event_shot_name(i: i32) -> String {
    combat_scratch()
        .lock()
        .ok()
        .and_then(|s| {
            s.events.get(i as usize).map(|ev| match ev {
                SimEvent::CastEnded { .. } => String::new(),
                SimEvent::BulletHit(h) | SimEvent::Graze(h) => h.shot_name.clone(),
                SimEvent::WallHit(w) => w.shot_name.clone(),
            })
        })
        .unwrap_or_default()
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_event_velocity(i: i32, axis: i32) -> f64 {
    combat_scratch()
        .lock()
        .ok()
        .and_then(|s| {
            s.events.get(i as usize).map(|ev| {
                let vel = match ev {
                    SimEvent::CastEnded { .. } => Vec3::ZERO,
                    SimEvent::BulletHit(h) | SimEvent::Graze(h) => h.velocity,
                    SimEvent::WallHit(w) => w.velocity,
                };
                match axis {
                    0 => vel.x,
                    1 => vel.y,
                    _ => vel.z,
                }
            })
        })
        .unwrap_or(0.0)
}

const SYNC_BATCH_MAGIC: &[u8; 4] = b"KSKB";
const SYNC_BATCH_SOFT_CAP: usize = 200_000;

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_outbound_packet_count(dim_id: i32) -> i32 {
    outbound_packets()
        .lock()
        .ok()
        .and_then(|m| {
            let q = m.get(&(dim_id.max(0) as u32))?;
            if q.is_empty() {
                Some(0)
            } else {
                // Coalesce queued packets into a single batched `kiseki:sync` payload per tick
                // (or multiple frames only if total bytes exceed `SYNC_BATCH_SOFT_CAP`).
                let total_bytes: usize = q.iter().map(|p| p.len() + 4).sum();
                Some(((total_bytes / SYNC_BATCH_SOFT_CAP) + 1) as i32)
            }
        })
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_pop_outbound_packet(dim_id: i32) -> Vec<u8> {
    let Ok(mut m) = outbound_packets().lock() else {
        return Vec::new();
    };
    let Some(q) = m.get_mut(&(dim_id.max(0) as u32)) else {
        return Vec::new();
    };
    let Some(first) = q.pop_front() else {
        return Vec::new();
    };
    if q.is_empty() {
        return first;
    }
    let mut batch: Vec<Vec<u8>> = vec![first];
    let mut approx_len = 8 + 4 + batch[0].len();
    while let Some(front) = q.front() {
        if approx_len + 4 + front.len() > SYNC_BATCH_SOFT_CAP {
            break;
        }
        if let Some(pkt) = q.pop_front() {
            approx_len += 4 + pkt.len();
            batch.push(pkt);
        }
    }
    let mut out = Vec::with_capacity(approx_len);
    out.extend_from_slice(SYNC_BATCH_MAGIC);
    out.extend_from_slice(&(batch.len() as u32).to_le_bytes());
    for pkt in &batch {
        out.extend_from_slice(&(pkt.len() as u32).to_le_bytes());
        out.extend_from_slice(pkt);
    }
    out
}

/// Applies an opaque binary `SyncPacket` received over multiplayer `CustomPacketPayload`.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_client_apply_sync_packet(packet_bytes: Vec<u8>) -> i32 {
    client_apply_sync_packet(&packet_bytes)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_cast_pattern_name(cast_id: i64) -> String {
    cast_pattern_names()
        .lock()
        .ok()
        .and_then(|m| m.get(&cast_id).cloned())
        .unwrap_or_default()
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_release_cast_meta(cast_id: i64) {
    if let Ok(mut m) = cast_pattern_names().lock() {
        m.remove(&cast_id);
    }
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_bind_host_symbol(kind_tag: i32, symbol: String, value: f64) {
    let kind = match kind_tag {
        0 => BindingKind::Asset,
        1 => BindingKind::Material,
        2 => BindingKind::Parameter,
        3 => BindingKind::Anchor,
        _ => return,
    };
    if !value.is_finite() {
        return;
    }
    if let Ok(mut extra) = extra_host_bindings().lock() {
        if let Some(slot) = extra.iter_mut().find(|(k, s, _)| *k == kind && *s == symbol) {
            slot.2 = value;
        } else {
            extra.push((kind, symbol, value));
        }
    }
    rebuild_and_apply_host_bindings();
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_clear_tag_snapshots() {
    if let Ok(mut snaps) = extra_tag_snapshots().lock() {
        snaps.clear();
    }
    if let Ok(mut pairs) = ally_pairs().lock() {
        pairs.clear();
    }
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_active_caster_count(dim_id: i32) -> i32 {
    let dim = DimensionId(dim_id.max(0) as u32);
    let ids = server_scheduler()
        .and_then(|lock| lock.lock().ok())
        .map(|server| server.active_caster_ids(dim))
        .unwrap_or_default();
    let count = ids.len() as i32;
    if let Ok(mut scratch) = active_casters_scratch().lock() {
        *scratch = ids;
    }
    count
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_active_caster_id(idx: i32) -> i32 {
    active_casters_scratch()
        .lock()
        .ok()
        .and_then(|s| s.get(idx as usize).copied())
        .unwrap_or(-1)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_push_ally_pair(caster_id: i32, ally_id: i32) {
    if let Ok(mut pairs) = ally_pairs().lock() {
        pairs.push((caster_id, ally_id));
    }
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
#[allow(clippy::too_many_arguments)]
pub fn native_push_tag_snapshot(
    tag: String,
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
) {
    if let Ok(mut snaps) = extra_tag_snapshots().lock() {
        snaps.push(EntitySnapshot::new(
            tag,
            Vec3::new(x, y, z),
            Vec3::new(vx * 20.0, vy * 20.0, vz * 20.0),
        ));
    }
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_set_pattern_damage(name: String, damage: f32) {
    if damage.is_finite()
        && damage >= 0.0
        && let Ok(mut m) = pattern_damages().lock()
    {
        m.insert(name, damage);
    }
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_pattern_hit_damage(cast_id: i64) -> f32 {
    let custom = cast_pattern_names()
        .lock()
        .ok()
        .and_then(|names| {
            let pname = names.get(&cast_id)?;
            pattern_damages().lock().ok()?.get(pname).copied()
        });
    custom.unwrap_or_else(|| mod_config().server.default_hit_damage)
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
#[allow(clippy::too_many_arguments)]
pub fn native_cast_pattern_id(
    dim_id: i32,
    name: String,
    ox: f64,
    oy: f64,
    oz: f64,
    yaw_deg: f32,
    pitch_deg: f32,
    caster_id: i32,
) -> i64 {
    match cast_named_at_local_in_dim(
        dim_id, &name, ox, oy, oz, yaw_deg, pitch_deg, 256.0, true, caster_id,
    ) {
        Ok((cast_id, _)) => cast_id.0 as i64,
        Err(err) => {
            eprintln!("[kiseki-mc] cast '{name}' failed: {err}");
            -1
        }
    }
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_default_hit_damage() -> f32 {
    mod_config().server.default_hit_damage
}

/// Despawns a single bullet unit in `dim_id` on both server and client (`KillUnitsBatch`).
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_despawn_bullet_unit(dim_id: i32, cast_id: i64, unit_id: i32) {
    let dim = DimensionId(dim_id.max(0) as u32);
    let Some(lock) = server_scheduler() else {
        return;
    };
    let packets = {
        let Ok(mut server) = lock.lock() else {
            return;
        };
        let t_kill = server
            .clock_sync_packet(dim)
            .ok()
            .and_then(|pkt| match pkt {
                kiseki_mc_core::SyncPacket::ClockSync { server_time, .. } => Some(server_time),
                _ => None,
            })
            .unwrap_or(0.0);
        server
            .apply_cast_control(
                dim,
                CastId(cast_id as u64),
                CastControlOp::KillUnitsBatch {
                    t_kill,
                    local_unit_ids: vec![unit_id as u32],
                },
            )
            .unwrap_or_default()
    };
    for out in &packets {
        enqueue_outbound_sync_packet(dim, &out.packet);
    }
}

/// Stages a single block solidity edit into `dim_id` for the next batched server tick flush.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn stage_voxel_delta(dim_id: i32, x: i32, y: i32, z: i32, solid: bool) {
    let Some(lock) = server_scheduler() else {
        return;
    };
    if let Ok(mut server) = lock.lock() {
        server.stage_voxel_delta(DimensionId(dim_id as u32), x, y, z, solid);
    }
}

/// Applies an opaque binary `SyncPacket` (or `KSKB` coalesced batch) received by the client over MC networking.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn client_apply_sync_packet(packet_bytes: &[u8]) -> i32 {
    let Ok(mut client) = client_scheduler().lock() else {
        return -1;
    };
    let result: Result<(), String> = if packet_bytes.len() >= 8
        && &packet_bytes[0..4] == SYNC_BATCH_MAGIC
    {
        let count = u32::from_le_bytes([
            packet_bytes[4],
            packet_bytes[5],
            packet_bytes[6],
            packet_bytes[7],
        ]) as usize;
        let mut cursor = 8usize;
        let mut res = Ok(());
        for _ in 0..count {
            if cursor + 4 > packet_bytes.len() {
                res = Err("truncated KSKB sync batch header".to_owned());
                break;
            }
            let len = u32::from_le_bytes([
                packet_bytes[cursor],
                packet_bytes[cursor + 1],
                packet_bytes[cursor + 2],
                packet_bytes[cursor + 3],
            ]) as usize;
            cursor += 4;
            if cursor + len > packet_bytes.len() {
                res = Err("truncated KSKB sync batch payload".to_owned());
                break;
            }
            if let Err(err) = client.apply_packet_bytes(&packet_bytes[cursor..cursor + len]) {
                res = Err(err.to_string());
                break;
            }
            cursor += len;
        }
        res
    } else {
        client
            .apply_packet_bytes(packet_bytes)
            .map_err(|e| e.to_string())
    };

    match result {
        Ok(()) => {
            KisekiSharedState::set_client_gpu_segments(client.gpu_segments_used() as i32);
            KisekiSharedState::set_client_active_casts(client.subscribed_cast_count() as i32);
            0
        }
        Err(err) => {
            eprintln!("[kiseki-mc] client_apply_sync_packet error: {err}");
            -1
        }
    }
}

/// Extracts Tier-A CPU fallback instances (`80 B` `ExportInstanceAbi` stride) into `out_bytes`.
#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn client_extract_fallback_frame(camera_f64: &[f64], out_bytes: &mut [u8]) -> i32 {
    if camera_f64.len() < 16 {
        return -1;
    }
    let Ok(client) = client_scheduler().lock() else {
        return -1;
    };
    let camera = CameraSnapshot {
        position: Vec3::new(camera_f64[0], camera_f64[1], camera_f64[2]),
        forward: Vec3::new(camera_f64[3], camera_f64[4], camera_f64[5]),
        right: Vec3::new(camera_f64[6], camera_f64[7], camera_f64[8]),
        up: Vec3::new(camera_f64[9], camera_f64[10], camera_f64[11]),
        near: camera_f64[12],
        far: camera_f64[13],
        fov_y_rad: camera_f64[14],
        aspect: camera_f64[15],
    };
    match client.extract_cpu_fallback_bytes_into(&camera, out_bytes) {
        Ok(count) => count as i32,
        Err(err) => {
            eprintln!("[kiseki-mc] client_extract_fallback_frame error: {err}");
            -1
        }
    }
}

// ---------------------------------------------------------------------------
// Public Java Modder API (dev.kiseki.api.*)
// ---------------------------------------------------------------------------

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
fn native_mc_version() -> String {
    version::detected_version()
        .map(|v| v.raw.clone())
        .unwrap_or_else(|| "unknown".to_string())
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
pub fn native_register_named_dmk(name: String, dmk_source: String) -> i32 {
    match register_named_dmk_spell(&name, &dmk_source) {
        Ok((_, count)) => count as i32,
        Err(err) => {
            eprintln!("[kiseki-mc] KisekiApi.registerNamedDmk('{name}') error: {err}");
            -1
        }
    }
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
fn native_cast_named(
    name: String,
    ox: f64,
    oy: f64,
    oz: f64,
    visibility_range: f32,
    collidable: bool,
) -> i64 {
    match cast_named_at_local(&name, ox, oy, oz, visibility_range, collidable) {
        Ok((cast_id, _)) => cast_id.0 as i64,
        Err(err) => {
            eprintln!("[kiseki-mc] KisekiApi.castNamed('{name}') error: {err}");
            -1
        }
    }
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
fn native_cast_named_directed(
    name: String,
    ox: f64,
    oy: f64,
    oz: f64,
    mc_yaw_deg: f32,
    mc_pitch_deg: f32,
    visibility_range: f32,
    collidable: bool,
) -> i64 {
    match cast_named_at_local_directed(
        &name,
        ox,
        oy,
        oz,
        mc_yaw_deg,
        mc_pitch_deg,
        visibility_range,
        collidable,
    ) {
        Ok((cast_id, _)) => cast_id.0 as i64,
        Err(err) => {
            eprintln!("[kiseki-mc] KisekiApi.castNamedDirected('{name}') error: {err}");
            -1
        }
    }
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
fn native_reload_spells_dir() -> i32 {
    spells::list_named_spells().len() as i32
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
fn native_list_spells() -> String {
    format_spell_list()
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
fn native_cancel_cast(dim_id: i32, cast_id: i64, t_kill: f64) -> bool {
    let Some(lock) = server_scheduler() else {
        return false;
    };
    let Ok(mut server) = lock.lock() else {
        return false;
    };
    server
        .apply_cast_control(
            DimensionId(dim_id as u32),
            CastId(cast_id as u64),
            CastControlOp::CancelCast { t_kill },
        )
        .is_ok()
}

#[mocha_native(class = "dev/kiseki/internal/KisekiRuntime")]
fn native_clear_volume(
    dim_id: i32,
    cast_id: i64,
    cx: f64,
    cy: f64,
    cz: f64,
    radius: f64,
    t_kill: f64,
    mask: i32,
) -> bool {
    let Some(lock) = server_scheduler() else {
        return false;
    };
    let Ok(mut server) = lock.lock() else {
        return false;
    };
    server
        .apply_cast_control(
            DimensionId(dim_id as u32),
            CastId(cast_id as u64),
            CastControlOp::ClearVolume {
                center: Vec3::new(cx, cy, cz),
                radius,
                t_kill,
                mask: mask as u32,
            },
        )
        .is_ok()
}

/// Internal JVM bytecode facade (`dev.kiseki.internal.KisekiBridge`) invoked by
/// loader-specific crates (`kiseki-mc-neoforge-26-4`, future `kiseki-mc-fabric-26-4`).
#[mocha_class("dev/kiseki/internal/KisekiBridge")]
pub struct KisekiBridge;

#[mocha_class_impl]
impl KisekiBridge {
    /// Initializes the Kiseki runtime for `loader_name`.
    pub fn on_loader_init(loader_name: String) {
        crate::native_on_loader_init(loader_name);
    }

    /// Advances the Overworld server tick and returns the resulting `world_epoch`.
    pub fn advance_overworld_tick() -> i64 {
        let epoch: i64 = crate::native_advance_overworld_tick();
        epoch
    }
}

/// Public Java entrypoint (`dev.kiseki.api.KisekiApi`) callable by third-party Java Modders.
#[mocha_class("dev/kiseki/api/KisekiApi")]
pub struct KisekiApi;

#[mocha_class_impl]
impl KisekiApi {
    /// Returns whether the Kiseki runtime is enabled (`0 JNI` off-heap read).
    #[rename("isEnabled")]
    pub fn is_enabled() -> bool {
        KisekiSharedState::enabled()
    }

    /// Returns the detected Minecraft version string (e.g. `"26.4"`).
    #[rename("mcVersion")]
    pub fn mc_version() -> String {
        native_mc_version()
    }

    /// Compiles and registers (or hot-replaces) a named `.dmk` spell card for third-party mods.
    /// Returns the expanded instance count, or `-1` on compile/validation error.
    #[rename("registerNamedDmk")]
    pub fn register_named_dmk(name: String, dmk_source: String) -> i32 {
        native_register_named_dmk(name, dmk_source)
    }

    /// Casts any registered named spell at `(ox, oy, oz)`.
    /// Returns the unique `castId`, or `-1` on error.
    #[rename("castNamed")]
    pub fn cast_named(
        name: String,
        ox: f64,
        oy: f64,
        oz: f64,
        visibility_range: f32,
        collidable: bool,
    ) -> i64 {
        native_cast_named(name, ox, oy, oz, visibility_range, collidable)
    }

    /// Casts any registered named spell at `(ox, oy, oz)` oriented along Minecraft look angles
    /// `(mcYawDeg, mcPitchDeg)` (matching `Entity.getYRot()` / `Entity.getXRot()`).
    #[rename("castNamedDirected")]
    pub fn cast_named_directed(
        name: String,
        ox: f64,
        oy: f64,
        oz: f64,
        mc_yaw_deg: f32,
        mc_pitch_deg: f32,
        visibility_range: f32,
        collidable: bool,
    ) -> i64 {
        native_cast_named_directed(
            name,
            ox,
            oy,
            oz,
            mc_yaw_deg,
            mc_pitch_deg,
            visibility_range,
            collidable,
        )
    }

    /// Hot-reloads all `*.dmk` spell cards from `config/kiseki/spells/` and returns the count loaded.
    #[rename("reloadSpellsDir")]
    pub fn reload_spells_dir() -> i32 {
        native_reload_spells_dir()
    }

    /// Returns a formatted summary of all registered spells.
    #[rename("listSpells")]
    pub fn list_spells() -> String {
        native_list_spells()
    }

    /// Cancels an active cast at simulation timestamp `tKill`.
    #[rename("cancelCast")]
    pub fn cancel_cast(dim_id: i32, cast_id: i64, t_kill: f64) -> bool {
        native_cancel_cast(dim_id, cast_id, t_kill)
    }

    /// Clears units within sphere `(cx, cy, cz, radius)` matching `mask` at `tKill`.
    #[rename("clearVolume")]
    pub fn clear_volume(
        dim_id: i32,
        cast_id: i64,
        cx: f64,
        cy: f64,
        cz: f64,
        radius: f64,
        t_kill: f64,
        mask: i32,
    ) -> bool {
        native_clear_volume(dim_id, cast_id, cx, cy, cz, radius, t_kill, mask)
    }
}
