//! Loader-agnostic public Java gameplay events (`dev.kiseki.api.event.*`) and listener bus.
//!
//! All events carry strongly-typed Minecraft references (`ServerLevel`, `Entity`, `LivingEntity`)
//! so third-party modders never need manual `level.getEntity(id)` lookups:
//! ```java
//! FROST_BOLT.onHit(ev -> {
//!     LivingEntity target = ev.getTarget();
//!     Entity caster = ev.getCaster();
//!     if (target != null) {
//!         target.addEffect(new MobEffectInstance(MobEffects.SLOWNESS, 60, 1));
//!     }
//! });
//! ```

use crate::common::commands::TypedHandleExt;
use mc_26_4_sys::net::minecraft::server::level::ServerLevel;
use mc_26_4_sys::net::minecraft::world::entity::{Entity, LivingEntity};
use mocha_jvm::{JvmObject, JvmStatic, mocha_bind, mocha_class, mocha_class_impl};

#[mocha_bind("java/util/ArrayList")]
pub trait JArrayList {
    #[ctor]
    fn new();
    fn add(&self, item: JvmObject) -> bool;
    fn size(&self) -> i32;
    fn get(&self, index: i32) -> JvmObject;
}

#[mocha_bind(interface = "java/util/function/Consumer")]
pub trait JConsumer {
    fn accept(&self, item: JvmObject);
}

/// Fired before a pattern is cast (cancellable).
#[mocha_class("dev/kiseki/api/event/KisekiSpellCastEvent")]
pub struct KisekiSpellCastEvent {
    pub spell_name: String,
    pub level: ServerLevel,
    pub caster: Entity,
    pub ox: f64,
    pub oy: f64,
    pub oz: f64,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub caster_entity_id: i32,
    pub cancelled: bool,
}

#[mocha_class_impl]
impl KisekiSpellCastEvent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        spell_name: String,
        level: ServerLevel,
        caster: Entity,
        ox: f64,
        oy: f64,
        oz: f64,
        yaw_deg: f32,
        pitch_deg: f32,
        caster_entity_id: i32,
    ) -> Self {
        Self {
            spell_name,
            level,
            caster,
            ox,
            oy,
            oz,
            yaw_deg,
            pitch_deg,
            caster_entity_id,
            cancelled: false,
        }
    }

    #[rename("getPatternName")]
    pub fn get_pattern_name(self) -> String {
        self.spell_name
    }

    #[rename("getLevel")]
    pub fn get_level(self) -> ServerLevel {
        self.level
    }

    #[rename("getCaster")]
    pub fn get_caster(self) -> Entity {
        self.caster
    }

    #[rename("isCancelled")]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    #[rename("setCancelled")]
    pub fn set_cancelled(&mut self, value: bool) {
        self.cancelled = value;
    }
}

/// Fired on the server when a bullet hits a living entity (cancellable; damage & despawn mutable).
#[mocha_class("dev/kiseki/api/event/KisekiBulletHitEvent")]
pub struct KisekiBulletHitEvent {
    pub cast_id: i64,
    pub pattern_name: String,
    pub level: ServerLevel,
    pub caster: Entity,
    pub target: LivingEntity,
    pub unit_id: i32,
    pub target_entity_id: i32,
    pub caster_entity_id: i32,
    pub hit_x: f64,
    pub hit_y: f64,
    pub hit_z: f64,
    pub damage: f32,
    pub despawn_bullet: bool,
    pub cancelled: bool,
}

#[mocha_class_impl]
impl KisekiBulletHitEvent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cast_id: i64,
        pattern_name: String,
        level: ServerLevel,
        caster: Entity,
        target: LivingEntity,
        unit_id: i32,
        target_entity_id: i32,
        caster_entity_id: i32,
        hit_x: f64,
        hit_y: f64,
        hit_z: f64,
        damage: f32,
        despawn_bullet: bool,
    ) -> Self {
        Self {
            cast_id,
            pattern_name,
            level,
            caster,
            target,
            unit_id,
            target_entity_id,
            caster_entity_id,
            hit_x,
            hit_y,
            hit_z,
            damage,
            despawn_bullet,
            cancelled: false,
        }
    }

    #[rename("getPatternName")]
    pub fn get_pattern_name(self) -> String {
        self.pattern_name
    }

    #[rename("getLevel")]
    pub fn get_level(self) -> ServerLevel {
        self.level
    }

    #[rename("getCaster")]
    pub fn get_caster(self) -> Entity {
        self.caster
    }

    #[rename("getTarget")]
    pub fn get_target(self) -> LivingEntity {
        self.target
    }

    #[rename("getDamage")]
    pub fn get_damage(&self) -> f32 {
        self.damage
    }

    #[rename("setDamage")]
    pub fn set_damage(&mut self, damage: f32) {
        self.damage = damage;
    }

    #[rename("shouldDespawnBullet")]
    pub fn should_despawn_bullet(&self) -> bool {
        self.despawn_bullet
    }

    #[rename("setDespawnBullet")]
    pub fn set_despawn_bullet(&mut self, despawn: bool) {
        self.despawn_bullet = despawn;
    }

    #[rename("isCancelled")]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    #[rename("setCancelled")]
    pub fn set_cancelled(&mut self, value: bool) {
        self.cancelled = value;
    }
}

/// Fired once per `(castId, unitId, playerEntityId)` when a bullet grazes a player's outer ring.
#[mocha_class("dev/kiseki/api/event/KisekiGrazeEvent")]
pub struct KisekiGrazeEvent {
    pub cast_id: i64,
    pub pattern_name: String,
    pub level: ServerLevel,
    pub caster: Entity,
    pub player: Entity,
    pub unit_id: i32,
    pub player_entity_id: i32,
    pub caster_entity_id: i32,
    pub graze_x: f64,
    pub graze_y: f64,
    pub graze_z: f64,
}

#[mocha_class_impl]
impl KisekiGrazeEvent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cast_id: i64,
        pattern_name: String,
        level: ServerLevel,
        caster: Entity,
        player: Entity,
        unit_id: i32,
        player_entity_id: i32,
        caster_entity_id: i32,
        graze_x: f64,
        graze_y: f64,
        graze_z: f64,
    ) -> Self {
        Self {
            cast_id,
            pattern_name,
            level,
            caster,
            player,
            unit_id,
            player_entity_id,
            caster_entity_id,
            graze_x,
            graze_y,
            graze_z,
        }
    }

    #[rename("getPatternName")]
    pub fn get_pattern_name(self) -> String {
        self.pattern_name
    }

    #[rename("getLevel")]
    pub fn get_level(self) -> ServerLevel {
        self.level
    }

    #[rename("getCaster")]
    pub fn get_caster(self) -> Entity {
        self.caster
    }

    #[rename("getPlayer")]
    pub fn get_player(self) -> Entity {
        self.player
    }
}

/// Fired on the server when a bullet impacts a solid voxel wall (cancellable; despawn mutable).
#[mocha_class("dev/kiseki/api/event/KisekiBulletWallHitEvent")]
pub struct KisekiBulletWallHitEvent {
    pub cast_id: i64,
    pub pattern_name: String,
    pub level: ServerLevel,
    pub caster: Entity,
    pub unit_id: i32,
    pub caster_entity_id: i32,
    pub hit_x: f64,
    pub hit_y: f64,
    pub hit_z: f64,
    pub despawn_bullet: bool,
    pub cancelled: bool,
}

#[mocha_class_impl]
impl KisekiBulletWallHitEvent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cast_id: i64,
        pattern_name: String,
        level: ServerLevel,
        caster: Entity,
        unit_id: i32,
        caster_entity_id: i32,
        hit_x: f64,
        hit_y: f64,
        hit_z: f64,
        despawn_bullet: bool,
    ) -> Self {
        Self {
            cast_id,
            pattern_name,
            level,
            caster,
            unit_id,
            caster_entity_id,
            hit_x,
            hit_y,
            hit_z,
            despawn_bullet,
            cancelled: false,
        }
    }

    #[rename("getPatternName")]
    pub fn get_pattern_name(self) -> String {
        self.pattern_name
    }

    #[rename("getLevel")]
    pub fn get_level(self) -> ServerLevel {
        self.level
    }

    #[rename("getCaster")]
    pub fn get_caster(self) -> Entity {
        self.caster
    }

    #[rename("shouldDespawnBullet")]
    pub fn should_despawn_bullet(&self) -> bool {
        self.despawn_bullet
    }

    #[rename("setDespawnBullet")]
    pub fn set_despawn_bullet(&mut self, despawn: bool) {
        self.despawn_bullet = despawn;
    }

    #[rename("isCancelled")]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    #[rename("setCancelled")]
    pub fn set_cancelled(&mut self, value: bool) {
        self.cancelled = value;
    }
}

/// Fired on the server when an active pattern cast naturally expires or is cancelled.
#[mocha_class("dev/kiseki/api/event/KisekiSpellEndEvent")]
pub struct KisekiSpellEndEvent {
    pub cast_id: i64,
    pub pattern_name: String,
    pub level: ServerLevel,
    pub cancelled: bool,
}

#[mocha_class_impl]
impl KisekiSpellEndEvent {
    pub fn new(cast_id: i64, pattern_name: String, level: ServerLevel, cancelled: bool) -> Self {
        Self {
            cast_id,
            pattern_name,
            level,
            cancelled,
        }
    }

    #[rename("getPatternName")]
    pub fn get_pattern_name(self) -> String {
        self.pattern_name
    }

    #[rename("getLevel")]
    pub fn get_level(self) -> ServerLevel {
        self.level
    }
}

/// Loader-agnostic public event bus (`dev.kiseki.api.event.KisekiEvents`).
#[mocha_class("dev/kiseki/api/event/KisekiEvents")]
pub struct KisekiEvents;

#[mocha_class_impl]
impl KisekiEvents {
    pub const SPELL_CAST_LISTENERS: JvmStatic<JArrayList> = JvmStatic::new();
    pub const BULLET_HIT_LISTENERS: JvmStatic<JArrayList> = JvmStatic::new();
    pub const BULLET_WALL_HIT_LISTENERS: JvmStatic<JArrayList> = JvmStatic::new();
    pub const GRAZE_LISTENERS: JvmStatic<JArrayList> = JvmStatic::new();
    pub const SPELL_END_LISTENERS: JvmStatic<JArrayList> = JvmStatic::new();
    pub const BUS_INIT: JvmStatic<bool> = JvmStatic::new();

    fn ensure_init() {
        if Self::BUS_INIT.get() {
            return;
        }
        Self::SPELL_CAST_LISTENERS.set(JArrayList::new());
        Self::BULLET_HIT_LISTENERS.set(JArrayList::new());
        Self::BULLET_WALL_HIT_LISTENERS.set(JArrayList::new());
        Self::GRAZE_LISTENERS.set(JArrayList::new());
        Self::SPELL_END_LISTENERS.set(JArrayList::new());
        Self::BUS_INIT.set(true);
    }

    #[rename("onSpellCast")]
    pub fn on_spell_cast(handler: JConsumer) {
        Self::ensure_init();
        let list: JArrayList = Self::SPELL_CAST_LISTENERS.get();
        let _added: bool = JArrayList::add(list, handler.cast::<JvmObject>());
    }

    #[rename("onBulletHit")]
    pub fn on_bullet_hit(handler: JConsumer) {
        Self::ensure_init();
        let list: JArrayList = Self::BULLET_HIT_LISTENERS.get();
        let _added: bool = JArrayList::add(list, handler.cast::<JvmObject>());
    }

    #[rename("onBulletWallHit")]
    pub fn on_bullet_wall_hit(handler: JConsumer) {
        Self::ensure_init();
        let list: JArrayList = Self::BULLET_WALL_HIT_LISTENERS.get();
        let _added: bool = JArrayList::add(list, handler.cast::<JvmObject>());
    }

    #[rename("onGraze")]
    pub fn on_graze(handler: JConsumer) {
        Self::ensure_init();
        let list: JArrayList = Self::GRAZE_LISTENERS.get();
        let _added: bool = JArrayList::add(list, handler.cast::<JvmObject>());
    }

    #[rename("onSpellEnd")]
    pub fn on_spell_end(handler: JConsumer) {
        Self::ensure_init();
        let list: JArrayList = Self::SPELL_END_LISTENERS.get();
        let _added: bool = JArrayList::add(list, handler.cast::<JvmObject>());
    }

    pub fn dispatch_spell_cast(ev: KisekiSpellCastEvent) {
        Self::ensure_init();
        let list: JArrayList = Self::SPELL_CAST_LISTENERS.get();
        let n: i32 = JArrayList::size(list);
        let mut i: i32 = 0i32;
        while i < n {
            let consumer: JConsumer = JArrayList::get(list, i).cast::<JConsumer>();
            JConsumer::accept(consumer, ev.cast::<JvmObject>());
            i = i + 1i32;
        }
    }

    pub fn dispatch_bullet_hit(ev: KisekiBulletHitEvent) {
        Self::ensure_init();
        let list: JArrayList = Self::BULLET_HIT_LISTENERS.get();
        let n: i32 = JArrayList::size(list);
        let mut i: i32 = 0i32;
        while i < n {
            let consumer: JConsumer = JArrayList::get(list, i).cast::<JConsumer>();
            JConsumer::accept(consumer, ev.cast::<JvmObject>());
            i = i + 1i32;
        }
    }

    pub fn dispatch_bullet_wall_hit(ev: KisekiBulletWallHitEvent) {
        Self::ensure_init();
        let list: JArrayList = Self::BULLET_WALL_HIT_LISTENERS.get();
        let n: i32 = JArrayList::size(list);
        let mut i: i32 = 0i32;
        while i < n {
            let consumer: JConsumer = JArrayList::get(list, i).cast::<JConsumer>();
            JConsumer::accept(consumer, ev.cast::<JvmObject>());
            i = i + 1i32;
        }
    }

    pub fn dispatch_graze(ev: KisekiGrazeEvent) {
        Self::ensure_init();
        let list: JArrayList = Self::GRAZE_LISTENERS.get();
        let n: i32 = JArrayList::size(list);
        let mut i: i32 = 0i32;
        while i < n {
            let consumer: JConsumer = JArrayList::get(list, i).cast::<JConsumer>();
            JConsumer::accept(consumer, ev.cast::<JvmObject>());
            i = i + 1i32;
        }
    }

    pub fn dispatch_spell_end(ev: KisekiSpellEndEvent) {
        Self::ensure_init();
        let list: JArrayList = Self::SPELL_END_LISTENERS.get();
        let n: i32 = JArrayList::size(list);
        let mut i: i32 = 0i32;
        while i < n {
            let consumer: JConsumer = JArrayList::get(list, i).cast::<JConsumer>();
            JConsumer::accept(consumer, ev.cast::<JvmObject>());
            i = i + 1i32;
        }
    }
}
