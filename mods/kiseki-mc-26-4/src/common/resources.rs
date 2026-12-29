//! Standard Minecraft `ResourceManager` loader for:
//! - Data-pack `.dmk` patterns (`data/<namespace>/kiseki/patterns/<path>.dmk`)
//! - Client resource-pack `.obj` 3D bullet meshes (`assets/<namespace>/<path>.obj`)
//!
//! Automatically synchronizes whenever the server's `ResourceManager` instance changes
//! (server startup and vanilla `/reload`) across both NeoForge and Fabric.

use crate::common::commands::TypedHandleExt;
use mc_26_4_sys::net::minecraft::client::Minecraft;
use mc_26_4_sys::net::minecraft::resources::Identifier;
use mc_26_4_sys::net::minecraft::server::MinecraftServer;
use mc_26_4_sys::net::minecraft::server::packs::resources::ResourceManager;
use mocha_jvm::{Array, JvmObject, JvmStatic, mocha_bind, mocha_class, mocha_class_impl};

#[mocha_bind("java/lang/System")]
pub trait JSystem {
    #[rename("identityHashCode")]
    fn identity_hash_code(obj: JvmObject) -> i32;
    #[rename("currentTimeMillis")]
    fn current_time_millis() -> i64;
}

#[mocha_bind("java/lang/String")]
pub trait JStringOps {
    #[rename("endsWith")]
    fn ends_with(&self, suffix: String) -> bool;
}

#[mocha_bind(interface = "java/util/Map")]
pub trait JMap {
    #[rename("entrySet")]
    fn entry_set(&self) -> JSet;
}

#[mocha_bind(interface = "java/util/Set")]
pub trait JSet {
    fn iterator(&self) -> JIterator;
}

#[mocha_bind(interface = "java/util/Iterator")]
pub trait JIterator {
    #[rename("hasNext")]
    fn has_next(&self) -> bool;
    fn next(&self) -> JvmObject;
}

#[mocha_bind(interface = "java/util/Map$Entry")]
pub trait JMapEntry {
    #[rename("getKey")]
    fn get_key(&self) -> JvmObject;
    #[rename("getValue")]
    fn get_value(&self) -> JvmObject;
}

#[mocha_bind("java/util/Optional")]
pub trait JOptional {
    #[rename("isPresent")]
    fn is_present(&self) -> bool;
    fn get(&self) -> JvmObject;
}

#[mocha_bind("java/io/InputStream")]
pub trait JInputStream {
    #[rename("readAllBytes")]
    fn read_all_bytes(&self) -> Array<i8>;
    fn close(&self);
}

#[mocha_bind("net/minecraft/server/packs/resources/Resource")]
pub trait JResource {
    fn open(&self) -> JInputStream;
}

#[mocha_bind(interface = "net/minecraft/server/packs/resources/ResourceManager$Selector")]
pub trait JResourceSelector {
    #[rename("isIncluded")]
    fn is_included(&self, id: Identifier) -> bool;
}

#[mocha_bind(interface = "net/minecraft/server/packs/resources/ResourceManager")]
pub trait JResourceManager {
    #[rename("listResources")]
    fn list_resources(&self, prefix: String, selector: JResourceSelector) -> JMap;
    #[rename("getResource")]
    fn get_resource(&self, id: Identifier) -> JOptional;
}

/// Selector matching `*.dmk` files under `data/<namespace>/kiseki/patterns/`.
#[mocha_class("dev/kiseki/mc/common/KisekiDmkSelector", implements = [JResourceSelector])]
pub struct KisekiDmkSelector;

#[mocha_class_impl]
impl KisekiDmkSelector {
    pub fn new() -> Self {
        Self
    }

    #[rename("isIncluded")]
    pub fn is_included(&self, id: Identifier) -> bool {
        let path: String = Identifier::getPath(id);
        JStringOps::ends_with(path.cast::<JStringOps>(), ".dmk")
    }
}

/// Selector matching `*.obj` files under `assets/<namespace>/kiseki/assets/`.
#[mocha_class("dev/kiseki/mc/common/KisekiObjSelector", implements = [JResourceSelector])]
pub struct KisekiObjSelector;

#[mocha_class_impl]
impl KisekiObjSelector {
    pub fn new() -> Self {
        Self
    }

    #[rename("isIncluded")]
    pub fn is_included(&self, id: Identifier) -> bool {
        let path: String = Identifier::getPath(id);
        JStringOps::ends_with(path.cast::<JStringOps>(), ".obj")
    }
}

/// Selector matching `*.png` files under `assets/<namespace>/kiseki/assets/`.
#[mocha_class("dev/kiseki/mc/common/KisekiPngSelector", implements = [JResourceSelector])]
pub struct KisekiPngSelector;

#[mocha_class_impl]
impl KisekiPngSelector {
    pub fn new() -> Self {
        Self
    }

    #[rename("isIncluded")]
    pub fn is_included(&self, id: Identifier) -> bool {
        let path: String = Identifier::getPath(id);
        JStringOps::ends_with(path.cast::<JStringOps>(), ".png")
    }
}

/// Loader-agnostic Minecraft data-pack & resource-pack loader (`dev.kiseki.mc.common.KisekiResourceLoader`).
#[mocha_class("dev/kiseki/mc/common/KisekiResourceLoader")]
pub struct KisekiResourceLoader;

#[mocha_class_impl]
impl KisekiResourceLoader {
    pub const LAST_RM_IDENTITY: JvmStatic<i32> = JvmStatic::new();
    pub const LAST_CLIENT_SYNC_MS: JvmStatic<i64> = JvmStatic::new();
    pub const LAST_CLIENT_FINGERPRINT: JvmStatic<i32> = JvmStatic::new();
    pub const SELECTOR: JvmStatic<JResourceSelector> = JvmStatic::new();
    pub const SELECTOR_INIT: JvmStatic<bool> = JvmStatic::new();
    pub const OBJ_SELECTOR: JvmStatic<JResourceSelector> = JvmStatic::new();
    pub const PNG_SELECTOR: JvmStatic<JResourceSelector> = JvmStatic::new();
    pub const ASSET_SELECTORS_INIT: JvmStatic<bool> = JvmStatic::new();

    /// Marks client resource-pack assets dirty so the next render frame rescans `kiseki/assets/`.
    pub fn invalidate_client_assets() {
        Self::LAST_CLIENT_SYNC_MS.set(0i64);
    }

    fn ensure_asset_selectors() {
        if !Self::ASSET_SELECTORS_INIT.get() {
            let obj: KisekiObjSelector = KisekiObjSelector::new();
            let png: KisekiPngSelector = KisekiPngSelector::new();
            Self::OBJ_SELECTOR.set(obj.cast::<JResourceSelector>());
            Self::PNG_SELECTOR.set(png.cast::<JResourceSelector>());
            Self::ASSET_SELECTORS_INIT.set(true);
        }
    }

    /// Synchronizes File-as-Asset visual resources from `assets/<ns>/kiseki/assets/*.{obj,png}`.
    ///
    /// Note: `Minecraft.getResourceManager()` is a singleton `ReloadableResourceManager` whose
    /// object identity never changes across `F3+T` or resource-pack toggles, so we fingerprint the
    /// live `Resource` wrapper identities at most once every 1.5s (and immediately on world load /
    /// `/reload`), only rebuilding pipelines when the resource set actually changed.
    pub fn ensure_client_assets_synced() {
        let now_ms: i64 = JSystem::current_time_millis();
        let last_ms: i64 = Self::LAST_CLIENT_SYNC_MS.get();
        if last_ms > 0i64 && (now_ms - last_ms) < 1500i64 {
            return;
        }
        Self::LAST_CLIENT_SYNC_MS.set(now_ms);

        let mc: Minecraft = Minecraft::getInstance();
        let rm: ResourceManager = Minecraft::getResourceManager(mc);
        Self::ensure_asset_selectors();
        let jrm: JResourceManager = rm.cast::<JResourceManager>();

        let obj_map: JMap =
            JResourceManager::list_resources(jrm, "kiseki/assets", Self::OBJ_SELECTOR.get());
        let png_map: JMap =
            JResourceManager::list_resources(jrm, "kiseki/assets", Self::PNG_SELECTOR.get());

        // Compute a lightweight fingerprint over the live `Resource` wrapper identities.
        let mut fp: i32 = 17i32;
        let obj_fp_iter: JIterator = JSet::iterator(JMap::entry_set(obj_map));
        while JIterator::has_next(obj_fp_iter) {
            let entry: JMapEntry = JIterator::next(obj_fp_iter).cast::<JMapEntry>();
            let res_obj: JvmObject = JMapEntry::get_value(entry);
            fp = fp * 31i32 + JSystem::identity_hash_code(res_obj);
        }
        let png_fp_iter: JIterator = JSet::iterator(JMap::entry_set(png_map));
        while JIterator::has_next(png_fp_iter) {
            let entry: JMapEntry = JIterator::next(png_fp_iter).cast::<JMapEntry>();
            let res_obj: JvmObject = JMapEntry::get_value(entry);
            fp = fp * 31i32 + JSystem::identity_hash_code(res_obj);
        }
        if fp == Self::LAST_CLIENT_FINGERPRINT.get() {
            return;
        }
        Self::LAST_CLIENT_FINGERPRINT.set(fp);
        crate::common::renderer::KisekiRenderBridge::clear_custom_passes();

        // Pass 1: register `.obj` 3D meshes first so same-stem `.png` textures attach to them.
        let obj_iter: JIterator = JSet::iterator(JMap::entry_set(obj_map));
        while JIterator::has_next(obj_iter) {
            let entry: JMapEntry = JIterator::next(obj_iter).cast::<JMapEntry>();
            let id: Identifier = JMapEntry::get_key(entry).cast::<Identifier>();
            let res: JResource = JMapEntry::get_value(entry).cast::<JResource>();
            let stream: JInputStream = JResource::open(res);
            let bytes: Array<i8> = JInputStream::read_all_bytes(stream);
            JInputStream::close(stream);
            let path: String = Identifier::getPath(id);
            let _slot: i32 = kiseki_mc_api::native_register_resource_pack_obj(path, bytes);
        }

        // Pass 2: bind `.png` textures (attaching to matching `.obj` or defaulting to 3D Sphere).
        let png_iter: JIterator = JSet::iterator(JMap::entry_set(png_map));
        let vsh: Identifier = Identifier::fromNamespaceAndPath("kiseki", "core/kiseki_mesh_textured");
        let fsh: Identifier = Identifier::fromNamespaceAndPath("kiseki", "core/kiseki_mesh_textured");
        while JIterator::has_next(png_iter) {
            let entry: JMapEntry = JIterator::next(png_iter).cast::<JMapEntry>();
            let id: Identifier = JMapEntry::get_key(entry).cast::<Identifier>();
            let path: String = Identifier::getPath(id);
            let asset_id: i32 = kiseki_mc_api::native_bind_resource_pack_texture_slot(path);
            if asset_id >= 0i32 {
                let _pass: i32 = crate::common::renderer::KisekiRenderBridge::register_custom_pass(
                    asset_id, vsh, fsh, id, true, false,
                );
            }
        }
    }

    fn selector() -> JResourceSelector {
        if !Self::SELECTOR_INIT.get() {
            let sel: KisekiDmkSelector = KisekiDmkSelector::new();
            Self::SELECTOR.set(sel.cast::<JResourceSelector>());
            Self::SELECTOR_INIT.set(true);
        }
        Self::SELECTOR.get()
    }

    /// Checks whether the server's `ResourceManager` changed (startup or `/reload`) and reloads
    /// all `data/<namespace>/kiseki/patterns/*.dmk` patterns automatically.
    pub fn ensure_synced(server: MinecraftServer) {
        let rm: ResourceManager = MinecraftServer::getResourceManager(server);
        let id_hash: i32 = JSystem::identity_hash_code(rm.cast::<JvmObject>());
        if id_hash != Self::LAST_RM_IDENTITY.get() {
            Self::LAST_RM_IDENTITY.set(id_hash);
            Self::invalidate_client_assets();
            let _loaded: i32 = Self::reload_from_manager(rm);
        }
    }

    /// Forces an immediate reload of all `data/<namespace>/kiseki/patterns/*.dmk` from `server`.
    pub fn reload_from_server(server: MinecraftServer) -> i32 {
        let rm: ResourceManager = MinecraftServer::getResourceManager(server);
        let id_hash: i32 = JSystem::identity_hash_code(rm.cast::<JvmObject>());
        Self::LAST_RM_IDENTITY.set(id_hash);
        Self::invalidate_client_assets();
        Self::reload_from_manager(rm)
    }

    fn reload_from_manager(rm: ResourceManager) -> i32 {
        let jrm: JResourceManager = rm.cast::<JResourceManager>();
        kiseki_mc_api::native_clear_datapack_libs();

        // 1. Preload shared `.dmk` library modules under `data/<ns>/kiseki/lib/`.
        let lib_map: JMap = JResourceManager::list_resources(jrm, "kiseki/lib", Self::selector());
        let lib_set: JSet = JMap::entry_set(lib_map);
        let lib_iter: JIterator = JSet::iterator(lib_set);
        while JIterator::has_next(lib_iter) {
            let entry: JMapEntry = JIterator::next(lib_iter).cast::<JMapEntry>();
            let id: Identifier = JMapEntry::get_key(entry).cast::<Identifier>();
            let res: JResource = JMapEntry::get_value(entry).cast::<JResource>();
            let stream: JInputStream = JResource::open(res);
            let bytes: Array<i8> = JInputStream::read_all_bytes(stream);
            JInputStream::close(stream);
            let ns: String = Identifier::getNamespace(id);
            let path: String = Identifier::getPath(id);
            let _ok: bool = kiseki_mc_api::native_register_datapack_lib(ns, path, bytes);
        }

        // 2. Compile and register playable `.dmk` patterns under `data/<ns>/kiseki/patterns/`.
        let map: JMap = JResourceManager::list_resources(jrm, "kiseki/patterns", Self::selector());
        let set: JSet = JMap::entry_set(map);
        let iter: JIterator = JSet::iterator(set);
        let mut loaded: i32 = 0i32;

        while JIterator::has_next(iter) {
            let entry: JMapEntry = JIterator::next(iter).cast::<JMapEntry>();
            let id: Identifier = JMapEntry::get_key(entry).cast::<Identifier>();
            let res: JResource = JMapEntry::get_value(entry).cast::<JResource>();
            let stream: JInputStream = JResource::open(res);
            let bytes: Array<i8> = JInputStream::read_all_bytes(stream);
            JInputStream::close(stream);

            let ns: String = Identifier::getNamespace(id);
            let path: String = Identifier::getPath(id);
            if kiseki_mc_api::native_register_datapack_dmk(ns, path, bytes) {
                loaded = loaded + 1i32;
            }
        }
        loaded
    }

    /// Loads a Wavefront `.obj` 3D mesh from the client's `ResourceManager` (`assets/<ns>/<path>`)
    /// and registers it under `symbol`, returning the allocated `assetId` (`-1` if missing/invalid).
    pub fn load_client_mesh_obj(symbol: String, location: Identifier, directional: bool) -> i32 {
        let mc: Minecraft = Minecraft::getInstance();
        let rm: ResourceManager = Minecraft::getResourceManager(mc);
        let jrm: JResourceManager = rm.cast::<JResourceManager>();
        let opt: JOptional = JResourceManager::get_resource(jrm, location);
        if !JOptional::is_present(opt) {
            return -1i32;
        }
        let res: JResource = JOptional::get(opt).cast::<JResource>();
        let stream: JInputStream = JResource::open(res);
        let bytes: Array<i8> = JInputStream::read_all_bytes(stream);
        JInputStream::close(stream);
        kiseki_mc_api::native_register_mesh_obj_bytes(symbol, bytes, directional)
    }
}
