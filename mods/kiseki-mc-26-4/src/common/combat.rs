//! Pure JVM bytecode server-side combat & event dispatcher (`KisekiCombatTick`).
//!
//! Runs on `ServerTickEvent_Post` ONLY when active collidable casts exist:
//! 1. Fires `KisekiSpellEndEvent` for any casts that expired this tick.
//! 2. Queries entities inside the union AABB of active collidable casts (`Level::getEntities`).
//! 3. Runs continuous-time hit & deduplicated graze detection in `kiseki-mc-core`.
//! 4. Dispatches `KisekiGrazeEvent` and cancellable `KisekiBulletHitEvent` to `KisekiEvents`.
//! 5. Applies `LivingEntity::hurtServer(level, damageSources.magic(), damage)` and despawns hit
//!    bullets (`KillUnitsBatch`) unless cancelled by a listener.

use crate::common::api::{KisekiAttachedAnchors, KisekiCustomTags};
use crate::common::commands::TypedHandleExt;
use crate::common::resources::KisekiResourceLoader;
use kiseki_mc_api::events::{
    KisekiBulletHitEvent, KisekiBulletWallHitEvent, KisekiEvents, KisekiGrazeEvent,
    KisekiSpellEndEvent, McEntity, McLivingEntity, McServerLevel,
};
use mc_26_4_sys::java::util::List as JList;
use mc_26_4_sys::java::util::function::Predicate;
use mc_26_4_sys::net::minecraft::core::{BlockPos, BlockPos_MutableBlockPos};
use mc_26_4_sys::net::minecraft::resources::ResourceKey;
use mc_26_4_sys::net::minecraft::server::MinecraftServer;
use mc_26_4_sys::net::minecraft::server::level::{ServerLevel, ServerPlayer};
use mc_26_4_sys::net::minecraft::world::damagesource::{DamageSource, DamageSources};
use mc_26_4_sys::net::minecraft::world::entity::{Entity, LivingEntity};
use mc_26_4_sys::net::minecraft::world::level::block::state::{
    BlockBehaviour_BlockStateBase, BlockState,
};
use mc_26_4_sys::net::minecraft::world::level::{BlockGetter, Level};
use mc_26_4_sys::net::minecraft::world::phys::shapes::VoxelShape;
use mc_26_4_sys::net::minecraft::world::phys::{AABB, Vec3 as McVec3};
use mocha_jvm::{JvmObject, JvmStatic, mocha_bind, mocha_class, mocha_class_impl};

#[mocha_bind("net/minecraft/world/phys/shapes/VoxelShape")]
pub trait JVoxelShape {
    #[rename("isEmpty")]
    fn is_empty(&self) -> bool;
}

#[mocha_bind("java/lang/Object")]
pub trait JObjectExt {
    #[rename("toString")]
    fn to_string(&self) -> String;
}

#[mocha_bind(interface = "java/util/List")]
pub trait JUtilList {
    fn size(&self) -> i32;
    fn get(&self, index: i32) -> JvmObject;
}

/// Non-null `java.util.function.Predicate` that pre-filters `Level.getEntities` to `LivingEntity`.
#[mocha_class("dev/kiseki/mc/neoforge/KisekiLivingSelector", implements = [Predicate])]
pub struct KisekiLivingSelector;

#[mocha_class_impl]
impl KisekiLivingSelector {
    pub fn new() -> Self {
        Self
    }

    pub fn test(&self, obj: JvmObject) -> bool {
        obj.is_instance::<LivingEntity>()
    }
}

/// Pure JVM bytecode server tick combat & event bridge (zero raw JNI!).
#[mocha_class("dev/kiseki/mc/neoforge/KisekiCombatTick")]
pub struct KisekiCombatTick;

#[mocha_class_impl]
impl KisekiCombatTick {
    pub const LIVING_SELECTOR: JvmStatic<Predicate> = JvmStatic::new();
    pub const SELECTOR_INIT: JvmStatic<bool> = JvmStatic::new();

    fn living_selector() -> Predicate {
        if !Self::SELECTOR_INIT.get() {
            let sel: KisekiLivingSelector = KisekiLivingSelector::new();
            Self::LIVING_SELECTOR.set(sel.cast::<Predicate>());
            Self::SELECTOR_INIT.set(true);
        }
        Self::LIVING_SELECTOR.get()
    }
    pub fn level_dim_id(base_level: Level) -> i32 {
        let key: ResourceKey = Level::dimension(base_level);
        let key_str: String = JObjectExt::to_string(key.cast::<JObjectExt>());
        kiseki_mc_api::native_resolve_dimension_id(key_str)
    }

    pub fn on_block_break_direct(base_level: Level, pos: BlockPos) {
        let lvl_obj: JvmObject = base_level.cast::<JvmObject>();
        if !lvl_obj.is_instance::<ServerLevel>() {
            return;
        }
        let dim_id: i32 = Self::level_dim_id(base_level);
        let packed: i64 = BlockPos::asLong(pos);
        kiseki_mc_api::stage_voxel_delta(
            dim_id,
            BlockPos::getX(packed),
            BlockPos::getY(packed),
            BlockPos::getZ(packed),
            false,
        );
    }

    pub fn on_block_place_direct(base_level: Level, pos: BlockPos, state: BlockState) {
        let lvl_obj: JvmObject = base_level.cast::<JvmObject>();
        if !lvl_obj.is_instance::<ServerLevel>() {
            return;
        }
        let dim_id: i32 = Self::level_dim_id(base_level);
        let state_base: BlockBehaviour_BlockStateBase = state.cast::<BlockBehaviour_BlockStateBase>();
        let mut solid: bool = false;
        if !BlockBehaviour_BlockStateBase::isAir(state_base) {
            let shape: VoxelShape = BlockBehaviour_BlockStateBase::getCollisionShape(
                state_base,
                base_level.cast::<BlockGetter>(),
                pos,
            );
            solid = !JVoxelShape::is_empty(shape.cast::<JVoxelShape>());
        }
        let packed: i64 = BlockPos::asLong(pos);
        kiseki_mc_api::stage_voxel_delta(
            dim_id,
            BlockPos::getX(packed),
            BlockPos::getY(packed),
            BlockPos::getZ(packed),
            solid,
        );
    }

    pub fn on_server_level_unload_direct(base_level: Level) {
        let dim_id: i32 = Self::level_dim_id(base_level);
        kiseki_mc_api::native_unload_dimension(dim_id);
    }

    fn sync_active_voxel_sections(
        dim_id: i32,
        base_level: Level,
        min_x: f64,
        min_y: f64,
        min_z: f64,
        max_x: f64,
        max_y: f64,
        max_z: f64,
    ) {
        let min_cx: i32 = (min_x as i32) >> 4i32;
        let max_cx: i32 = (max_x as i32) >> 4i32;
        let min_cy: i32 = (min_y as i32) >> 4i32;
        let max_cy: i32 = (max_y as i32) >> 4i32;
        let min_cz: i32 = (min_z as i32) >> 4i32;
        let max_cz: i32 = (max_z as i32) >> 4i32;

        // Expand outward from the active bounds center (up to ±3 sections = ±48 blocks) so the
        // cast origin's own chunk section and immediate walls are always synced on tick 1 instead
        // of wasting ticks scanning distant corner air/bedrock sections.
        let center_cx: i32 = (((min_x + max_x) * 0.5) as i32) >> 4i32;
        let center_cy: i32 = (((min_y + max_y) * 0.5) as i32) >> 4i32;
        let center_cz: i32 = (((min_z + max_z) * 0.5) as i32) >> 4i32;

        let mut scanned_sections: i32 = 0i32;
        let mpos: BlockPos_MutableBlockPos = BlockPos_MutableBlockPos::new();
        let bpos: BlockPos = mpos.cast::<BlockPos>();

        let mut ring: i32 = 0i32;
        while ring <= 3i32 && scanned_sections < 2i32 {
            let mut ox: i32 = -ring;
            while ox <= ring && scanned_sections < 2i32 {
                let cx: i32 = center_cx + ox;
                if cx >= min_cx && cx <= max_cx {
                    let mut oy: i32 = -ring;
                    while oy <= ring && scanned_sections < 2i32 {
                        let cy: i32 = center_cy + oy;
                        if cy >= min_cy && cy <= max_cy {
                            let mut oz: i32 = -ring;
                            while oz <= ring && scanned_sections < 2i32 {
                                let cz: i32 = center_cz + oz;
                                let on_shell: bool = ox == -ring
                                    || ox == ring
                                    || oy == -ring
                                    || oy == ring
                                    || oz == -ring
                                    || oz == ring;
                                if on_shell
                                    && cz >= min_cz
                                    && cz <= max_cz
                                    && kiseki_mc_api::native_claim_voxel_section(dim_id, cx, cy, cz)
                                {
                                    scanned_sections = scanned_sections + 1i32;
                                    let bx0: i32 = cx << 4i32;
                                    let by0: i32 = cy << 4i32;
                                    let bz0: i32 = cz << 4i32;
                                    let mut dx: i32 = 0i32;
                                    while dx < 16i32 {
                                        let mut dy: i32 = 0i32;
                                        while dy < 16i32 {
                                            let mut dz: i32 = 0i32;
                                            while dz < 16i32 {
                                                let wx: i32 = bx0 + dx;
                                                let wy: i32 = by0 + dy;
                                                let wz: i32 = bz0 + dz;
                                                let _set: BlockPos_MutableBlockPos =
                                                    BlockPos_MutableBlockPos::set(mpos, wx, wy, wz);
                                                let state: BlockState =
                                                    Level::getBlockState(base_level, bpos);
                                                let sb: BlockBehaviour_BlockStateBase =
                                                    state.cast::<BlockBehaviour_BlockStateBase>();
                                                if !BlockBehaviour_BlockStateBase::isAir(sb) {
                                                    let shape: VoxelShape =
                                                        BlockBehaviour_BlockStateBase::getCollisionShape(
                                                            sb,
                                                            base_level.cast::<BlockGetter>(),
                                                            bpos,
                                                        );
                                                    if !JVoxelShape::is_empty(
                                                        shape.cast::<JVoxelShape>(),
                                                    ) {
                                                        kiseki_mc_api::stage_voxel_delta(
                                                            dim_id, wx, wy, wz, true,
                                                        );
                                                    }
                                                }
                                                dz = dz + 1i32;
                                            }
                                            dy = dy + 1i32;
                                        }
                                        dx = dx + 1i32;
                                    }
                                }
                                oz = oz + 1i32;
                            }
                        }
                        oy = oy + 1i32;
                    }
                }
                ox = ox + 1i32;
            }
            ring = ring + 1i32;
        }
    }

    /// Loader-agnostic server level tick: pre-syncs voxels, advances dimension tick,
    /// runs entity/graze/wall queries, and dispatches all `KisekiEvents`.
    /// Returns the resolved `dim_id` so the caller can broadcast queued `SyncPacket`s.
    pub fn on_server_level_tick_core(level: ServerLevel, base_level: Level) -> i32 {
        let server: MinecraftServer = ServerLevel::getServer(level);
        KisekiResourceLoader::ensure_synced(server);
        crate::common::commands::KisekiCliReply::flush_watch_notifications(server);
        let dim_id: i32 = Self::level_dim_id(base_level);

        // 0. If collidable casts are active in this dimension, pre-sync unsynced voxel sections
        //    BEFORE advancing the tick so newly scanned walls flush on tick 1.
        let has_combat_bounds: bool = kiseki_mc_api::native_prepare_combat_tick(dim_id);
        let min_x: f64 = kiseki_mc_api::native_combat_bound(0i32) - 2.0;
        let min_y: f64 = kiseki_mc_api::native_combat_bound(1i32) - 2.0;
        let min_z: f64 = kiseki_mc_api::native_combat_bound(2i32) - 2.0;
        let max_x: f64 = kiseki_mc_api::native_combat_bound(3i32) + 2.0;
        let max_y: f64 = kiseki_mc_api::native_combat_bound(4i32) + 2.0;
        let max_z: f64 = kiseki_mc_api::native_combat_bound(5i32) + 2.0;
        if has_combat_bounds {
            Self::sync_active_voxel_sections(
                dim_id, base_level, min_x, min_y, min_z, max_x, max_y, max_z,
            );
        }

        // 0b. Update any entity-attached dynamic anchors before advancing the tick.
        KisekiAttachedAnchors::tick_dimension(dim_id);

        // 1. Advance this dimension's server tick (flushes voxel deltas & enqueues CastEnded events).
        let _epoch: i64 = kiseki_mc_api::native_advance_dimension_tick(dim_id);

        // 2. When collidable casts are active, sample entities and append combat SimEvents.
        if has_combat_bounds {
            let box_bb: AABB = AABB::new(min_x, min_y, min_z, max_x, max_y, max_z);

            let null_ent: Entity = JvmObject::null().cast::<Entity>();
            let living_pred: Predicate = Self::living_selector();
            let raw_list: JList = Level::getEntities(base_level, null_ent, box_bb, living_pred);
            let list: JUtilList = raw_list.cast::<JUtilList>();
            let count: i32 = JUtilList::size(list);

            kiseki_mc_api::native_clear_tag_snapshots();
            let mut i: i32 = 0i32;
            while i < count {
                let obj: JvmObject = JUtilList::get(list, i);
                if obj.is_instance::<LivingEntity>() {
                    let ent: Entity = obj.cast::<Entity>();
                    if Entity::isAlive(ent) {
                        let is_player: bool = obj.is_instance::<ServerPlayer>();
                        let vel: McVec3 = Entity::getDeltaMovement(ent);
                        let ex: f64 = Entity::getX(ent);
                        let ey: f64 = Entity::getY(ent);
                        let ez: f64 = Entity::getZ(ent);
                        let evx: f64 = McVec3::x(vel);
                        let evy: f64 = McVec3::y(vel);
                        let evz: f64 = McVec3::z(vel);
                        kiseki_mc_api::native_push_combat_entity(
                            Entity::getId(ent),
                            is_player,
                            ex,
                            ey,
                            ez,
                            evx,
                            evy,
                            evz,
                            Entity::getBbWidth(ent),
                            Entity::getBbHeight(ent),
                        );
                        KisekiCustomTags::evaluate_entity(ent, ex, ey, ez, evx, evy, evz);
                    }
                }
                i = i + 1i32;
            }

            // Sample vanilla MC `Entity.isAlliedTo(caster)` pairs (teams, tamed pets, factions)
            // so `ally` matches teammates/pets and `target` excludes them automatically.
            let caster_count: i32 = kiseki_mc_api::native_active_caster_count(dim_id);
            let mut ci: i32 = 0i32;
            while ci < caster_count {
                let caster_id: i32 = kiseki_mc_api::native_active_caster_id(ci);
                if caster_id >= 0i32 {
                    let caster_ent: Entity = ServerLevel::getEntity(level, caster_id);
                    let caster_obj: JvmObject = caster_ent.cast::<JvmObject>();
                    if caster_obj.is_instance::<Entity>() {
                        let mut ei: i32 = 0i32;
                        while ei < count {
                            let obj: JvmObject = JUtilList::get(list, ei);
                            if obj.is_instance::<LivingEntity>() {
                                let ent: Entity = obj.cast::<Entity>();
                                let eid: i32 = Entity::getId(ent);
                                if eid != caster_id
                                    && Entity::isAlive(ent)
                                    && Entity::isAlliedTo(ent, caster_ent)
                                {
                                    kiseki_mc_api::native_push_ally_pair(caster_id, eid);
                                }
                            }
                            ei = ei + 1i32;
                        }
                    }
                }
                ci = ci + 1i32;
            }

            let _queued: i32 = kiseki_mc_api::native_run_combat_queries(dim_id);
        }

        // 3. Single unified dispatch loop over all queued SimEvents for this tick.
        let ev_count: i32 = kiseki_mc_api::native_event_count();
        if ev_count <= 0i32 {
            return dim_id;
        }

        let mc_level: McServerLevel = level.cast::<McServerLevel>();
        let mut idx: i32 = 0i32;
        while idx < ev_count {
            let kind: i32 = kiseki_mc_api::native_event_kind(idx);
            let cast_id: i64 = kiseki_mc_api::native_event_cast_id(idx);
            let pname: String = kiseki_mc_api::native_cast_pattern_name(cast_id);

            if kind == 0i32 {
                // SimEvent::CastEnded
                let cancelled: bool = kiseki_mc_api::native_event_flag(idx);
                let ev: KisekiSpellEndEvent =
                    KisekiSpellEndEvent::new(cast_id, pname, mc_level, cancelled);
                KisekiEvents::dispatch_spell_end(ev);
                KisekiAttachedAnchors::detach_cast(cast_id);
                kiseki_mc_api::native_release_cast_meta(cast_id);
            } else if kind == 2i32 {
                // SimEvent::Graze
                let player_id: i32 = kiseki_mc_api::native_event_target_id(idx);
                let caster_id: i32 = kiseki_mc_api::native_event_caster_id(idx);
                let caster: McEntity = if caster_id >= 0i32 {
                    ServerLevel::getEntity(level, caster_id).cast::<McEntity>()
                } else {
                    JvmObject::null().cast::<McEntity>()
                };
                let player: McEntity = ServerLevel::getEntity(level, player_id).cast::<McEntity>();
                let gev: KisekiGrazeEvent = KisekiGrazeEvent::new(
                    cast_id,
                    pname,
                    kiseki_mc_api::native_event_shot_name(idx),
                    mc_level,
                    caster,
                    player,
                    kiseki_mc_api::native_event_unit_id(idx),
                    player_id,
                    caster_id,
                    kiseki_mc_api::native_event_coord(idx, 0i32),
                    kiseki_mc_api::native_event_coord(idx, 1i32),
                    kiseki_mc_api::native_event_coord(idx, 2i32),
                );
                KisekiEvents::dispatch_graze(gev);
            } else if kind == 3i32 {
                // SimEvent::WallHit
                let unit_id: i32 = kiseki_mc_api::native_event_unit_id(idx);
                let caster_id: i32 = kiseki_mc_api::native_event_caster_id(idx);
                let caster: McEntity = if caster_id >= 0i32 {
                    ServerLevel::getEntity(level, caster_id).cast::<McEntity>()
                } else {
                    JvmObject::null().cast::<McEntity>()
                };
                let wev: KisekiBulletWallHitEvent = KisekiBulletWallHitEvent::new(
                    cast_id,
                    pname,
                    kiseki_mc_api::native_event_shot_name(idx),
                    mc_level,
                    caster,
                    unit_id,
                    caster_id,
                    kiseki_mc_api::native_event_coord(idx, 0i32),
                    kiseki_mc_api::native_event_coord(idx, 1i32),
                    kiseki_mc_api::native_event_coord(idx, 2i32),
                    kiseki_mc_api::native_event_velocity(idx, 0i32),
                    kiseki_mc_api::native_event_velocity(idx, 1i32),
                    kiseki_mc_api::native_event_velocity(idx, 2i32),
                    kiseki_mc_api::native_event_flag(idx),
                );
                KisekiEvents::dispatch_bullet_wall_hit(wev);
                if !wev.is_cancelled() && wev.should_despawn_bullet() {
                    kiseki_mc_api::native_despawn_bullet_unit(dim_id, cast_id, unit_id);
                }
            } else if kind == 1i32 {
                // SimEvent::BulletHit
                let hit_dmg: f32 = kiseki_mc_api::native_pattern_hit_damage(cast_id);
                let unit_id: i32 = kiseki_mc_api::native_event_unit_id(idx);
                let target_id: i32 = kiseki_mc_api::native_event_target_id(idx);
                let caster_id: i32 = kiseki_mc_api::native_event_caster_id(idx);
                let hx: f64 = kiseki_mc_api::native_event_coord(idx, 0i32);
                let hy: f64 = kiseki_mc_api::native_event_coord(idx, 1i32);
                let hz: f64 = kiseki_mc_api::native_event_coord(idx, 2i32);
                let despawn_default: bool = kiseki_mc_api::native_event_flag(idx);

                let caster: McEntity = if caster_id >= 0i32 {
                    ServerLevel::getEntity(level, caster_id).cast::<McEntity>()
                } else {
                    JvmObject::null().cast::<McEntity>()
                };
                let target_ent: Entity = ServerLevel::getEntity(level, target_id);
                let target_obj: JvmObject = target_ent.cast::<JvmObject>();
                let target_living: LivingEntity = if target_obj.is_instance::<LivingEntity>() {
                    target_obj.cast::<LivingEntity>()
                } else {
                    JvmObject::null().cast::<LivingEntity>()
                };

                let hev: KisekiBulletHitEvent = KisekiBulletHitEvent::new(
                    cast_id,
                    pname,
                    kiseki_mc_api::native_event_shot_name(idx),
                    mc_level,
                    caster,
                    target_living.cast::<McLivingEntity>(),
                    unit_id,
                    target_id,
                    caster_id,
                    hx,
                    hy,
                    hz,
                    kiseki_mc_api::native_event_velocity(idx, 0i32),
                    kiseki_mc_api::native_event_velocity(idx, 1i32),
                    kiseki_mc_api::native_event_velocity(idx, 2i32),
                    hit_dmg,
                    despawn_default,
                );
                KisekiEvents::dispatch_bullet_hit(hev);

                if !hev.is_cancelled() {
                    if target_obj.is_instance::<LivingEntity>() {
                        let dmg: f32 = hev.get_damage();
                        if dmg > 0.0f32 {
                            let sources: DamageSources = Level::damageSources(base_level);
                            let magic_src: DamageSource = DamageSources::magic(sources);
                            let _hurt: bool =
                                LivingEntity::hurtServer(target_living, level, magic_src, dmg);
                        }
                    }
                    if hev.should_despawn_bullet() {
                        kiseki_mc_api::native_despawn_bullet_unit(dim_id, cast_id, unit_id);
                    }
                }
            }

            idx = idx + 1i32;
        }

        dim_id
    }
}
