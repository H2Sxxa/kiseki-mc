//! Pure JVM bytecode server-side combat & event dispatcher (`KisekiCombatTick`).
//!
//! Runs on `ServerTickEvent_Post` ONLY when active collidable casts exist:
//! 1. Fires `KisekiSpellEndEvent` for any casts that expired this tick.
//! 2. Queries entities inside the union AABB of active collidable casts (`Level::getEntities`).
//! 3. Runs continuous-time hit & deduplicated graze detection in `kiseki-mc-core`.
//! 4. Dispatches `KisekiGrazeEvent` and cancellable `KisekiBulletHitEvent` to `KisekiEvents`.
//! 5. Applies `LivingEntity::hurtServer(level, damageSources.magic(), damage)` and despawns hit
//!    bullets (`KillUnitsBatch`) unless cancelled by a listener.

use crate::common::api::KisekiCustomTags;
use crate::common::commands::TypedHandleExt;
use crate::common::events::{
    KisekiBulletHitEvent, KisekiBulletWallHitEvent, KisekiEvents, KisekiGrazeEvent,
    KisekiSpellEndEvent,
};
use mc_26_4_sys::java::util::List as JList;
use mc_26_4_sys::java::util::function::Predicate;
use mc_26_4_sys::net::minecraft::core::{BlockPos, BlockPos_MutableBlockPos};
use mc_26_4_sys::net::minecraft::resources::ResourceKey;
use mc_26_4_sys::net::minecraft::server::level::{ServerLevel, ServerPlayer};
use mc_26_4_sys::net::minecraft::world::damagesource::{DamageSource, DamageSources};
use mc_26_4_sys::net::minecraft::world::entity::{Entity, LivingEntity};
use mc_26_4_sys::net::minecraft::world::level::Level;
use mc_26_4_sys::net::minecraft::world::level::block::state::{
    BlockBehaviour_BlockStateBase, BlockState,
};
use mc_26_4_sys::net::minecraft::world::phys::{AABB, Vec3 as McVec3};
use mocha_jvm::{JvmObject, JvmStatic, mocha_bind, mocha_class, mocha_class_impl};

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
        let solid: bool = !BlockBehaviour_BlockStateBase::isAir(state_base)
            && BlockBehaviour_BlockStateBase::canOcclude(state_base);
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

        // Budget at most 4 newly discovered 16x16x16 sections per tick to keep tick time flat.
        let mut scanned_sections: i32 = 0i32;
        let mpos: BlockPos_MutableBlockPos = BlockPos_MutableBlockPos::new();
        let bpos: BlockPos = mpos.cast::<BlockPos>();

        let mut cx: i32 = min_cx;
        while cx <= max_cx && scanned_sections < 4i32 {
            let mut cy: i32 = min_cy;
            while cy <= max_cy && scanned_sections < 4i32 {
                let mut cz: i32 = min_cz;
                while cz <= max_cz && scanned_sections < 4i32 {
                    if kiseki_mc_api::native_claim_voxel_section(dim_id, cx, cy, cz) {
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
                                    let state: BlockState = Level::getBlockState(base_level, bpos);
                                    let sb: BlockBehaviour_BlockStateBase =
                                        state.cast::<BlockBehaviour_BlockStateBase>();
                                    if !BlockBehaviour_BlockStateBase::isAir(sb)
                                        && BlockBehaviour_BlockStateBase::canOcclude(sb)
                                    {
                                        kiseki_mc_api::stage_voxel_delta(dim_id, wx, wy, wz, true);
                                    }
                                    dz = dz + 1i32;
                                }
                                dy = dy + 1i32;
                            }
                            dx = dx + 1i32;
                        }
                    }
                    cz = cz + 1i32;
                }
                cy = cy + 1i32;
            }
            cx = cx + 1i32;
        }
    }

    /// Loader-agnostic server level tick: pre-syncs voxels, advances dimension tick,
    /// runs entity/graze/wall queries, and dispatches all `KisekiEvents`.
    /// Returns the resolved `dim_id` so the caller can broadcast queued `SyncPacket`s.
    pub fn on_server_level_tick_core(level: ServerLevel, base_level: Level) -> i32 {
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

        // 1. Advance this dimension's server tick (flushes staged voxel deltas & GCs expired casts).
        let _epoch: i64 = kiseki_mc_api::native_advance_dimension_tick(dim_id);

        // 2. Dispatch KisekiSpellEndEvent for any casts that naturally expired this tick.
        let ended_count: i32 = kiseki_mc_api::native_ended_cast_count();
        let mut e_idx: i32 = 0i32;
        while e_idx < ended_count {
            let cid: i64 = kiseki_mc_api::native_ended_cast_id(e_idx);
            let pname: String = kiseki_mc_api::native_cast_pattern_name(cid);
            let ev: KisekiSpellEndEvent = KisekiSpellEndEvent::new(cid, pname, level, false);
            KisekiEvents::dispatch_spell_end(ev);
            kiseki_mc_api::native_release_cast_meta(cid);
            e_idx = e_idx + 1i32;
        }

        // 3. Skip entity sampling completely when no collidable casts are active in this dimension.
        if !has_combat_bounds {
            return dim_id;
        }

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

        // 5. Run continuous-time hit, graze, and wall-impact queries in Rust.
        let hit_count: i32 = kiseki_mc_api::native_run_combat_queries(dim_id);

        // 5. Dispatch KisekiGrazeEvent for every newly grazed player.
        let graze_count: i32 = kiseki_mc_api::native_graze_count();
        let mut g_idx: i32 = 0i32;
        while g_idx < graze_count {
            let g_cast_id: i64 = kiseki_mc_api::native_graze_cast_id(g_idx);
            let g_pname: String = kiseki_mc_api::native_cast_pattern_name(g_cast_id);
            let g_player_id: i32 = kiseki_mc_api::native_graze_player_id(g_idx);
            let g_caster_id: i32 = kiseki_mc_api::native_graze_caster_id(g_idx);
            let g_caster: Entity = if g_caster_id >= 0i32 {
                ServerLevel::getEntity(level, g_caster_id)
            } else {
                JvmObject::null().cast::<Entity>()
            };
            let g_player: Entity = ServerLevel::getEntity(level, g_player_id);
            let gev: KisekiGrazeEvent = KisekiGrazeEvent::new(
                g_cast_id,
                g_pname,
                level,
                g_caster,
                g_player,
                kiseki_mc_api::native_graze_unit_id(g_idx),
                g_player_id,
                g_caster_id,
                kiseki_mc_api::native_graze_coord(g_idx, 0i32),
                kiseki_mc_api::native_graze_coord(g_idx, 1i32),
                kiseki_mc_api::native_graze_coord(g_idx, 2i32),
            );
            KisekiEvents::dispatch_graze(gev);
            g_idx = g_idx + 1i32;
        }

        // 5b. Dispatch KisekiBulletWallHitEvent for bullets striking solid voxel walls.
        let wall_count: i32 = kiseki_mc_api::native_wall_hit_count();
        let mut w_idx: i32 = 0i32;
        while w_idx < wall_count {
            let w_cast_id: i64 = kiseki_mc_api::native_wall_hit_cast_id(w_idx);
            let w_pname: String = kiseki_mc_api::native_cast_pattern_name(w_cast_id);
            let w_unit_id: i32 = kiseki_mc_api::native_wall_hit_unit_id(w_idx);
            let w_caster_id: i32 = kiseki_mc_api::native_wall_hit_caster_id(w_idx);
            let w_caster: Entity = if w_caster_id >= 0i32 {
                ServerLevel::getEntity(level, w_caster_id)
            } else {
                JvmObject::null().cast::<Entity>()
            };
            let wev: KisekiBulletWallHitEvent = KisekiBulletWallHitEvent::new(
                w_cast_id,
                w_pname,
                level,
                w_caster,
                w_unit_id,
                w_caster_id,
                kiseki_mc_api::native_wall_hit_coord(w_idx, 0i32),
                kiseki_mc_api::native_wall_hit_coord(w_idx, 1i32),
                kiseki_mc_api::native_wall_hit_coord(w_idx, 2i32),
                true,
            );
            KisekiEvents::dispatch_bullet_wall_hit(wev);
            if !wev.is_cancelled() && wev.should_despawn_bullet() {
                kiseki_mc_api::native_despawn_bullet_unit(dim_id, w_cast_id, w_unit_id);
            }
            w_idx = w_idx + 1i32;
        }

        if hit_count <= 0i32 {
            return dim_id;
        }

        // 6. Dispatch cancellable KisekiBulletHitEvent, apply damage, and despawn hit bullets.
        let sources: DamageSources = Level::damageSources(base_level);
        let magic_src: DamageSource = DamageSources::magic(sources);

        let mut h_idx: i32 = 0i32;
        while h_idx < hit_count {
            let cast_id: i64 = kiseki_mc_api::native_hit_cast_id(h_idx);
            let h_pname: String = kiseki_mc_api::native_cast_pattern_name(cast_id);
            let hit_dmg: f32 = kiseki_mc_api::native_pattern_hit_damage(cast_id);
            let unit_id: i32 = kiseki_mc_api::native_hit_unit_id(h_idx);
            let target_id: i32 = kiseki_mc_api::native_hit_target_id(h_idx);
            let caster_id: i32 = kiseki_mc_api::native_hit_caster_id(h_idx);
            let hx: f64 = kiseki_mc_api::native_hit_coord(h_idx, 0i32);
            let hy: f64 = kiseki_mc_api::native_hit_coord(h_idx, 1i32);
            let hz: f64 = kiseki_mc_api::native_hit_coord(h_idx, 2i32);
            let despawn_default: bool = kiseki_mc_api::native_hit_despawns(h_idx);

            let h_caster: Entity = if caster_id >= 0i32 {
                ServerLevel::getEntity(level, caster_id)
            } else {
                JvmObject::null().cast::<Entity>()
            };
            let target_ent: Entity = ServerLevel::getEntity(level, target_id);
            let target_obj: JvmObject = target_ent.cast::<JvmObject>();
            let h_target: LivingEntity = if target_obj.is_instance::<LivingEntity>() {
                target_obj.cast::<LivingEntity>()
            } else {
                JvmObject::null().cast::<LivingEntity>()
            };

            let hev: KisekiBulletHitEvent = KisekiBulletHitEvent::new(
                cast_id,
                h_pname,
                level,
                h_caster,
                h_target,
                unit_id,
                target_id,
                caster_id,
                hx,
                hy,
                hz,
                hit_dmg,
                despawn_default,
            );
            KisekiEvents::dispatch_bullet_hit(hev);

            if !hev.is_cancelled() {
                if target_obj.is_instance::<LivingEntity>() {
                    let dmg: f32 = hev.get_damage();
                    if dmg > 0.0f32 {
                        let _hurt: bool = LivingEntity::hurtServer(h_target, level, magic_src, dmg);
                    }
                }
                if hev.should_despawn_bullet() {
                    kiseki_mc_api::native_despawn_bullet_unit(dim_id, cast_id, unit_id);
                }
            }
            h_idx = h_idx + 1i32;
        }

        dim_id
    }
}
