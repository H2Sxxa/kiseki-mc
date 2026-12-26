//! Type-safe Brigadier `/kiseki` command suite compiled directly to JVM bytecode via
//! `mc-26-4-neoforge-sys` (`mocha bindgen`) — zero hand-typed JNI signature strings!
//!
//! Commands:
//! - `/kiseki demo`         — casts the built-in `demo` spell along player's look direction
//! - `/kiseki cast <name>`  — casts any spell from `config/kiseki/spells/*.dmk` or third-party mods
//! - `/kiseki info <name>`  — prints 5-category `BindingManifest` contract & binding status
//! - `/kiseki reload`       — hot-reloads `config/kiseki/spells/*.dmk` without restarting MC
//! - `/kiseki list`         — lists all registered spell names and instance counts
//! - `/kiseki status`       — prints runtime version, casts, GPU segments, and `world_epoch`
//! - `/kiseki clear`        — clears all active casts

use kiseki_mc_api::events::{KisekiEvents, KisekiSpellCastEvent, McEntity, McServerLevel};
use mc_26_4_sys::com::mojang::brigadier::builder::{
    ArgumentBuilder, LiteralArgumentBuilder, RequiredArgumentBuilder,
};
use mc_26_4_sys::com::mojang::brigadier::context::CommandContext;
use mc_26_4_sys::com::mojang::brigadier::tree::LiteralCommandNode;
use mc_26_4_sys::com::mojang::brigadier::{Command, CommandDispatcher};
use mc_26_4_sys::net::minecraft::commands::arguments::StringArgument;
use mc_26_4_sys::net::minecraft::commands::{CommandSourceStack, Commands};
use mc_26_4_sys::net::minecraft::network::chat::{Component, MutableComponent};
use mc_26_4_sys::net::minecraft::server::level::ServerLevel;
use mc_26_4_sys::net::minecraft::world::entity::Entity;
use mc_26_4_sys::net::minecraft::world::level::Level;
use mc_26_4_sys::net::minecraft::world::phys::{Vec2 as McVec2, Vec3 as McVec3};
use mocha_jvm::{JvmObject, mocha_class, mocha_class_impl, mocha_native};

/// Host-side type-check shim for Mocha's bytecode `.cast::<T>()` / `.is_instance::<T>()` translation.
pub trait TypedHandleExt {
    fn cast<T>(self) -> T;
    fn is_instance<T>(&self) -> bool;
}

impl<H> TypedHandleExt for H {
    fn cast<T>(self) -> T {
        unreachable!("handle casts are translated to JVM bytecode")
    }

    fn is_instance<T>(&self) -> bool {
        unreachable!("handle checks are translated to JVM bytecode")
    }
}

// ---------------------------------------------------------------------------
// Pure Rust native handlers (primitives + String only, zero raw JNI!)
// ---------------------------------------------------------------------------

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
#[allow(clippy::too_many_arguments)]
pub fn native_cast_spell(
    dim_id: i32,
    name: String,
    x: f64,
    y: f64,
    z: f64,
    yaw_deg: f32,
    pitch_deg: f32,
    caster_entity_id: i32,
) -> String {
    match kiseki_mc_api::cast_named_at_local_in_dim(
        dim_id,
        &name,
        x,
        y,
        z,
        yaw_deg,
        pitch_deg,
        256.0,
        true,
        caster_entity_id,
    ) {
        Ok((cast_id, gpu_segs)) => format!(
            "[Kiseki] Cast '{name}' (cast_id={}, gpu_segments={}) at ({:.1}, {:.1}, {:.1}) yaw={:.0}° pitch={:.0}°",
            cast_id.0, gpu_segs, x, y, z, yaw_deg, pitch_deg
        ),
        Err(err) => format!("[Kiseki] Cast failed: {err}"),
    }
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_spell_info(name: String) -> String {
    kiseki_mc_api::spell_info_summary(&name)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_reload_spells() -> String {
    let report = kiseki_mc_api::reload_spells_from_disk();
    let mut out = format!(
        "[Kiseki] Reloaded {} .dmk spell(s) from config/kiseki/spells/ ({} error(s)).",
        report.loaded,
        report.errors.len()
    );
    for err in report.errors.iter().take(5) {
        out.push_str(&format!("\n[Kiseki] Error: {err}"));
    }
    out
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_list_spells() -> String {
    kiseki_mc_api::format_spell_list()
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_status_summary() -> String {
    kiseki_mc_api::status_summary()
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_clear_casts() -> String {
    let cleared = kiseki_mc_api::clear_all_casts_local();
    format!("[Kiseki] Cleared {cleared} active cast(s).")
}

// ---------------------------------------------------------------------------
// Pure JVM bytecode Brigadier commands (100% compile-time type-checked!)
// ---------------------------------------------------------------------------

#[mocha_class("dev/kiseki/mc/neoforge/KisekiDemoCommand", implements = [Command])]
pub struct KisekiDemoCommand;

#[mocha_class_impl]
impl KisekiDemoCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        let pos: McVec3 = CommandSourceStack::getPosition(src);
        let rot: McVec2 = CommandSourceStack::getRotation(src);
        let ent: Entity = CommandSourceStack::getEntity(src);
        let ent_obj: JvmObject = ent.cast::<JvmObject>();
        let caster_id: i32 = if ent_obj.is_instance::<Entity>() {
            Entity::getId(ent)
        } else {
            -1i32
        };
        let ox: f64 = McVec3::x(pos);
        let oy: f64 = McVec3::y(pos) + 1.5;
        let oz: f64 = McVec3::z(pos);
        let yaw_deg: f32 = McVec2::y(rot);
        let pitch_deg: f32 = McVec2::x(rot);

        let slevel: ServerLevel = CommandSourceStack::getLevel(src);
        let cast_ev: KisekiSpellCastEvent = KisekiSpellCastEvent::new(
            "demo",
            slevel.cast::<McServerLevel>(),
            ent.cast::<McEntity>(),
            ox,
            oy,
            oz,
            yaw_deg,
            pitch_deg,
            caster_id,
        );
        KisekiEvents::dispatch_spell_cast(cast_ev);
        if cast_ev.is_cancelled() {
            return 0i32;
        }

        let dim_id: i32 = crate::common::combat::KisekiCombatTick::level_dim_id(slevel.cast::<Level>());
        let msg: String = crate::common::commands::native_cast_spell(
            dim_id, "demo", ox, oy, oz, yaw_deg, pitch_deg, caster_id,
        );
        let comp: MutableComponent = Component::literal(msg);
        CommandSourceStack::sendSystemMessage(src, comp.cast::<Component>());
        1i32
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiCastCommand", implements = [Command])]
pub struct KisekiCastCommand;

#[mocha_class_impl]
impl KisekiCastCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let name: String = StringArgument::getString(ctx, "name");
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        let pos: McVec3 = CommandSourceStack::getPosition(src);
        let rot: McVec2 = CommandSourceStack::getRotation(src);
        let ent: Entity = CommandSourceStack::getEntity(src);
        let ent_obj: JvmObject = ent.cast::<JvmObject>();
        let caster_id: i32 = if ent_obj.is_instance::<Entity>() {
            Entity::getId(ent)
        } else {
            -1i32
        };
        let ox: f64 = McVec3::x(pos);
        let oy: f64 = McVec3::y(pos) + 1.5;
        let oz: f64 = McVec3::z(pos);
        let yaw_deg: f32 = McVec2::y(rot);
        let pitch_deg: f32 = McVec2::x(rot);

        let slevel: ServerLevel = CommandSourceStack::getLevel(src);
        let cast_ev: KisekiSpellCastEvent = KisekiSpellCastEvent::new(
            name,
            slevel.cast::<McServerLevel>(),
            ent.cast::<McEntity>(),
            ox,
            oy,
            oz,
            yaw_deg,
            pitch_deg,
            caster_id,
        );
        KisekiEvents::dispatch_spell_cast(cast_ev);
        if cast_ev.is_cancelled() {
            return 0i32;
        }

        let dim_id: i32 = crate::common::combat::KisekiCombatTick::level_dim_id(slevel.cast::<Level>());
        let msg: String = crate::common::commands::native_cast_spell(
            dim_id, name, ox, oy, oz, yaw_deg, pitch_deg, caster_id,
        );
        let comp: MutableComponent = Component::literal(msg);
        CommandSourceStack::sendSystemMessage(src, comp.cast::<Component>());
        1i32
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiInfoCommand", implements = [Command])]
pub struct KisekiInfoCommand;

#[mocha_class_impl]
impl KisekiInfoCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let name: String = StringArgument::getString(ctx, "name");
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        let msg: String = crate::common::commands::native_spell_info(name);
        let comp: MutableComponent = Component::literal(msg);
        CommandSourceStack::sendSystemMessage(src, comp.cast::<Component>());
        1i32
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiReloadCommand", implements = [Command])]
pub struct KisekiReloadCommand;

#[mocha_class_impl]
impl KisekiReloadCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        let msg: String = crate::common::commands::native_reload_spells();
        let comp: MutableComponent = Component::literal(msg);
        CommandSourceStack::sendSystemMessage(src, comp.cast::<Component>());
        1i32
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiListCommand", implements = [Command])]
pub struct KisekiListCommand;

#[mocha_class_impl]
impl KisekiListCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        let msg: String = crate::common::commands::native_list_spells();
        let comp: MutableComponent = Component::literal(msg);
        CommandSourceStack::sendSystemMessage(src, comp.cast::<Component>());
        1i32
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiStatusCommand", implements = [Command])]
pub struct KisekiStatusCommand;

#[mocha_class_impl]
impl KisekiStatusCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        let msg: String = crate::common::commands::native_status_summary();
        let comp: MutableComponent = Component::literal(msg);
        CommandSourceStack::sendSystemMessage(src, comp.cast::<Component>());
        1i32
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiClearCommand", implements = [Command])]
pub struct KisekiClearCommand;

#[mocha_class_impl]
impl KisekiClearCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        let msg: String = crate::common::commands::native_clear_casts();
        let comp: MutableComponent = Component::literal(msg);
        CommandSourceStack::sendSystemMessage(src, comp.cast::<Component>());
        1i32
    }
}

/// Pure JVM bytecode Brigadier command tree registrar (100% compile-time verified!).
#[mocha_class("dev/kiseki/mc/neoforge/KisekiCommandRegistrar")]
pub struct KisekiCommandRegistrar;

#[mocha_class_impl]
impl KisekiCommandRegistrar {
    pub fn register_dispatcher(dispatcher: CommandDispatcher) {
        let root: LiteralArgumentBuilder = Commands::literal("kiseki");
        let root_ab: ArgumentBuilder = root.cast::<ArgumentBuilder>();

        let _r0: ArgumentBuilder = ArgumentBuilder::then(
            root_ab,
            ArgumentBuilder::executes(
                Commands::literal("demo").cast::<ArgumentBuilder>(),
                KisekiDemoCommand::new().cast::<Command>(),
            ),
        );
        let _r1: ArgumentBuilder = ArgumentBuilder::then(
            root_ab,
            ArgumentBuilder::executes(
                Commands::literal("reload").cast::<ArgumentBuilder>(),
                KisekiReloadCommand::new().cast::<Command>(),
            ),
        );
        let _r2: ArgumentBuilder = ArgumentBuilder::then(
            root_ab,
            ArgumentBuilder::executes(
                Commands::literal("list").cast::<ArgumentBuilder>(),
                KisekiListCommand::new().cast::<Command>(),
            ),
        );
        let _r3: ArgumentBuilder = ArgumentBuilder::then(
            root_ab,
            ArgumentBuilder::executes(
                Commands::literal("status").cast::<ArgumentBuilder>(),
                KisekiStatusCommand::new().cast::<Command>(),
            ),
        );
        let _r4: ArgumentBuilder = ArgumentBuilder::then(
            root_ab,
            ArgumentBuilder::executes(
                Commands::literal("clear").cast::<ArgumentBuilder>(),
                KisekiClearCommand::new().cast::<Command>(),
            ),
        );

        let cast_arg: RequiredArgumentBuilder = Commands::argument("name", StringArgument::word());
        let _c0: ArgumentBuilder = ArgumentBuilder::executes(
            cast_arg.cast::<ArgumentBuilder>(),
            KisekiCastCommand::new().cast::<Command>(),
        );
        let cast_lit: LiteralArgumentBuilder = Commands::literal("cast");
        let _c1: ArgumentBuilder = ArgumentBuilder::then(
            cast_lit.cast::<ArgumentBuilder>(),
            cast_arg.cast::<ArgumentBuilder>(),
        );
        let _r5: ArgumentBuilder = ArgumentBuilder::then(root_ab, cast_lit.cast::<ArgumentBuilder>());

        let info_arg: RequiredArgumentBuilder = Commands::argument("name", StringArgument::word());
        let _i0: ArgumentBuilder = ArgumentBuilder::executes(
            info_arg.cast::<ArgumentBuilder>(),
            KisekiInfoCommand::new().cast::<Command>(),
        );
        let info_lit: LiteralArgumentBuilder = Commands::literal("info");
        let _i1: ArgumentBuilder = ArgumentBuilder::then(
            info_lit.cast::<ArgumentBuilder>(),
            info_arg.cast::<ArgumentBuilder>(),
        );
        let _r6: ArgumentBuilder = ArgumentBuilder::then(root_ab, info_lit.cast::<ArgumentBuilder>());

        let _node: LiteralCommandNode = CommandDispatcher::register(dispatcher, root);
    }
}
