//! Fluent high-level public Java API (`dev.kiseki.api.Kiseki`, `dev.kiseki.api.KisekiPattern`).
//!
//! Lets third-party Minecraft modders register a `.dmk` pattern, set its base damage, bind
//! pattern-scoped hit/wall/graze/end callbacks, and fire it from any `Item` or `Entity` in
//! one self-contained declaration:
//! ```java
//! public static final KisekiPattern FROST_BOLT = Kiseki.pattern("mymod:frost_bolt", dmkSource)
//!     .damage(6.0f)
//!     .onHit(ev -> { /* only fires for mymod:frost_bolt */ })
//!     .register();
//!
//! // Inside Item.use() or Mob AI:
//! FROST_BOLT.cast(player);
//! ```

use crate::common::combat::KisekiCombatTick;
use crate::common::commands::TypedHandleExt;
use kiseki_mc_api::events::{
    JConsumer, KisekiBulletHitEvent, KisekiBulletWallHitEvent, KisekiEvents, KisekiGrazeEvent,
    KisekiSpellCastEvent, KisekiSpellEndEvent,
};
use mc_26_4_sys::net::minecraft::world::entity::Entity;
use mc_26_4_sys::net::minecraft::world::level::Level;
use mocha_jvm::{JvmObject, mocha_bind, mocha_class, mocha_class_impl};

#[mocha_bind("java/lang/String")]
pub trait JStringEq {
    fn equals(&self, other: JvmObject) -> bool;
}

/// Internal `Consumer<KisekiBulletHitEvent>` filter forwarding only events matching `pattern_name`.
#[mocha_class("dev/kiseki/api/KisekiPatternHitFilter", implements = [JConsumer])]
pub struct KisekiPatternHitFilter {
    pub pattern_name: String,
    pub inner: JConsumer,
}

#[mocha_class_impl]
impl KisekiPatternHitFilter {
    pub fn new(pattern_name: String, inner: JConsumer) -> Self {
        Self {
            pattern_name,
            inner,
        }
    }

    pub fn accept(self, item: JvmObject) {
        let ev: KisekiBulletHitEvent = item.cast::<KisekiBulletHitEvent>();
        if JStringEq::equals(
            self.pattern_name.cast::<JStringEq>(),
            ev.pattern_name.cast::<JvmObject>(),
        ) {
            JConsumer::accept(self.inner, item);
        }
    }
}

/// Internal `Consumer<KisekiBulletWallHitEvent>` filter forwarding only events matching `pattern_name`.
#[mocha_class("dev/kiseki/api/KisekiPatternWallFilter", implements = [JConsumer])]
pub struct KisekiPatternWallFilter {
    pub pattern_name: String,
    pub inner: JConsumer,
}

#[mocha_class_impl]
impl KisekiPatternWallFilter {
    pub fn new(pattern_name: String, inner: JConsumer) -> Self {
        Self {
            pattern_name,
            inner,
        }
    }

    pub fn accept(self, item: JvmObject) {
        let ev: KisekiBulletWallHitEvent = item.cast::<KisekiBulletWallHitEvent>();
        if JStringEq::equals(
            self.pattern_name.cast::<JStringEq>(),
            ev.pattern_name.cast::<JvmObject>(),
        ) {
            JConsumer::accept(self.inner, item);
        }
    }
}

/// Internal `Consumer<KisekiGrazeEvent>` filter forwarding only events matching `pattern_name`.
#[mocha_class("dev/kiseki/api/KisekiPatternGrazeFilter", implements = [JConsumer])]
pub struct KisekiPatternGrazeFilter {
    pub pattern_name: String,
    pub inner: JConsumer,
}

#[mocha_class_impl]
impl KisekiPatternGrazeFilter {
    pub fn new(pattern_name: String, inner: JConsumer) -> Self {
        Self {
            pattern_name,
            inner,
        }
    }

    pub fn accept(self, item: JvmObject) {
        let ev: KisekiGrazeEvent = item.cast::<KisekiGrazeEvent>();
        if JStringEq::equals(
            self.pattern_name.cast::<JStringEq>(),
            ev.pattern_name.cast::<JvmObject>(),
        ) {
            JConsumer::accept(self.inner, item);
        }
    }
}

/// Internal `Consumer<KisekiSpellEndEvent>` filter forwarding only events matching `pattern_name`.
#[mocha_class("dev/kiseki/api/KisekiPatternEndFilter", implements = [JConsumer])]
pub struct KisekiPatternEndFilter {
    pub pattern_name: String,
    pub inner: JConsumer,
}

#[mocha_class_impl]
impl KisekiPatternEndFilter {
    pub fn new(pattern_name: String, inner: JConsumer) -> Self {
        Self {
            pattern_name,
            inner,
        }
    }

    pub fn accept(self, item: JvmObject) {
        let ev: KisekiSpellEndEvent = item.cast::<KisekiSpellEndEvent>();
        if JStringEq::equals(
            self.pattern_name.cast::<JStringEq>(),
            ev.pattern_name.cast::<JvmObject>(),
        ) {
            JConsumer::accept(self.inner, item);
        }
    }
}

/// Fluent handle for a registered `.dmk` pattern (`dev.kiseki.api.KisekiPattern`).
#[mocha_class("dev/kiseki/api/KisekiPattern")]
pub struct KisekiPattern {
    pub name: String,
    pub source: String,
    pub has_source: bool,
}

#[mocha_class_impl]
impl KisekiPattern {
    pub fn new(name: String, source: String, has_source: bool) -> Self {
        Self {
            name,
            source,
            has_source,
        }
    }

    #[rename("getName")]
    pub fn get_name(self) -> String {
        self.name
    }

    /// Sets the default magic damage dealt by bullets from this pattern (`>= 0.0`).
    pub fn damage(self, dmg: f32) -> Self {
        kiseki_mc_api::native_set_pattern_damage(self.name, dmg);
        self
    }

    /// Subscribes a `Consumer<KisekiBulletHitEvent>` scoped exclusively to this pattern.
    #[rename("onHit")]
    pub fn on_hit(self, handler: JConsumer) -> Self {
        let filter: KisekiPatternHitFilter = KisekiPatternHitFilter::new(self.name, handler);
        KisekiEvents::on_bullet_hit(filter.cast::<JConsumer>());
        self
    }

    /// Subscribes a `Consumer<KisekiBulletWallHitEvent>` scoped exclusively to this pattern.
    #[rename("onWallHit")]
    pub fn on_wall_hit(self, handler: JConsumer) -> Self {
        let filter: KisekiPatternWallFilter = KisekiPatternWallFilter::new(self.name, handler);
        KisekiEvents::on_bullet_wall_hit(filter.cast::<JConsumer>());
        self
    }

    /// Subscribes a `Consumer<KisekiGrazeEvent>` scoped exclusively to this pattern.
    #[rename("onGraze")]
    pub fn on_graze(self, handler: JConsumer) -> Self {
        let filter: KisekiPatternGrazeFilter = KisekiPatternGrazeFilter::new(self.name, handler);
        KisekiEvents::on_graze(filter.cast::<JConsumer>());
        self
    }

    /// Subscribes a `Consumer<KisekiSpellEndEvent>` scoped exclusively to this pattern.
    #[rename("onEnd")]
    pub fn on_end(self, handler: JConsumer) -> Self {
        let filter: KisekiPatternEndFilter = KisekiPatternEndFilter::new(self.name, handler);
        KisekiEvents::on_spell_end(filter.cast::<JConsumer>());
        self
    }

    /// Compiles and registers this pattern's `.dmk` source.
    pub fn register(self) -> Self {
        if self.has_source {
            let _count: i32 = kiseki_mc_api::native_register_named_dmk(self.name, self.source);
        }
        self
    }

    /// Fires this pattern from `caster`'s eye position along its look direction, excluding
    /// `caster` from self-hit unless `friendly_fire` is enabled. Returns `castId` (`-1` if cancelled).
    pub fn cast(self, caster: Entity) -> i64 {
        let lvl: Level = Entity::level(caster);
        let ox: f64 = Entity::getX(caster);
        let oy: f64 = Entity::getEyeY(caster);
        let oz: f64 = Entity::getZ(caster);
        let yaw_deg: f32 = Entity::getYRot(caster, 1.0f32);
        let pitch_deg: f32 = Entity::getXRot(caster, 1.0f32);
        let caster_id: i32 = Entity::getId(caster);
        self.cast_at(lvl, ox, oy, oz, yaw_deg, pitch_deg, caster_id)
    }

    /// Fires this pattern at an arbitrary world position and look orientation in `level`.
    /// Pass `casterId = -1` when not owned by an entity. Returns `castId` (`-1` if cancelled).
    #[rename("castAt")]
    #[allow(clippy::too_many_arguments)]
    pub fn cast_at(
        self,
        level: Level,
        ox: f64,
        oy: f64,
        oz: f64,
        yaw_deg: f32,
        pitch_deg: f32,
        caster_id: i32,
    ) -> i64 {
        let cast_ev: KisekiSpellCastEvent =
            KisekiSpellCastEvent::new(self.name, ox, oy, oz, yaw_deg, pitch_deg, caster_id);
        KisekiEvents::dispatch_spell_cast(cast_ev);
        if cast_ev.is_cancelled() {
            return -1i64;
        }
        let dim_id: i32 = KisekiCombatTick::level_dim_id(level);
        kiseki_mc_api::native_cast_pattern_id(
            dim_id, self.name, ox, oy, oz, yaw_deg, pitch_deg, caster_id,
        )
    }
}

/// Public entry point (`dev.kiseki.api.Kiseki`) for defining and looking up `.dmk` patterns.
#[mocha_class("dev/kiseki/api/Kiseki")]
pub struct Kiseki;

#[mocha_class_impl]
impl Kiseki {
    /// Creates a new fluent [`KisekiPattern`] builder from `.dmk` source code.
    pub fn pattern(name: String, dmk_source: String) -> KisekiPattern {
        KisekiPattern::new(name, dmk_source, true)
    }

    /// Creates a [`KisekiPattern`] handle referencing a pattern loaded from `config/kiseki/spells/`
    /// or registered elsewhere.
    pub fn lookup(name: String) -> KisekiPattern {
        KisekiPattern::new(name, "", false)
    }
}
