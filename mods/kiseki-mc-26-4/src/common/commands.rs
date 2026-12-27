//! CLI-grade Brigadier `/kiseki` developer command suite compiled directly to JVM bytecode.
//!
//! Commands (all require OP / `Permissions.COMMANDS_GAMEMASTER`, with Tab completion):
//! - `/kiseki preview <pattern>`          — sandbox visual preview (`collidable = false`)
//! - `/kiseki clear`                      — clears all active casts
//! - `/kiseki info [pattern]`             — runtime overview or single-pattern binding diagnostics
//! - `/kiseki reload`                     — reloads data-pack `.dmk` patterns & `config/kiseki.toml`
//! - `/kiseki watch [on | off]`           — OS-native FS watcher (`notify`) for instant auto-reload
//! - `/kiseki config [set <k> <v>|reload]`— inspect, update, or reload `config/kiseki.toml`

use std::time::Instant;

use crate::common::resources::KisekiResourceLoader;
use mc_26_4_sys::com::mojang::brigadier::builder::{
    ArgumentBuilder, LiteralArgumentBuilder, RequiredArgumentBuilder,
};
use mc_26_4_sys::com::mojang::brigadier::context::CommandContext;
use mc_26_4_sys::com::mojang::brigadier::suggestion::{SuggestionProvider, SuggestionsBuilder};
use mc_26_4_sys::com::mojang::brigadier::tree::LiteralCommandNode;
use mc_26_4_sys::com::mojang::brigadier::{Command, CommandDispatcher};
use mc_26_4_sys::java::nio::file::Path as JPath;
use mc_26_4_sys::java::util::concurrent::CompletableFuture;
use mc_26_4_sys::java::util::function::{Predicate, Supplier};
use mc_26_4_sys::net::minecraft::commands::arguments::StringArgument;
use mc_26_4_sys::net::minecraft::commands::suggestions::{
    CustomSuggestion, ServerOnlyCustomSuggestion,
};
use mc_26_4_sys::net::minecraft::commands::{CommandSourceStack, Commands};
use mc_26_4_sys::net::minecraft::network::chat::{Component, MutableComponent};
use mc_26_4_sys::net::minecraft::server::MinecraftServer;
use mc_26_4_sys::net::minecraft::server::level::ServerLevel;
use mc_26_4_sys::net::minecraft::server::permissions::{
    PermissionCheck, PermissionCheck_Require, PermissionProviderCheck, Permissions,
};
use mc_26_4_sys::net::minecraft::server::players::PlayerList;
use mc_26_4_sys::net::minecraft::world::entity::Entity;
use mc_26_4_sys::net::minecraft::world::level::Level;
use mc_26_4_sys::net::minecraft::world::level::storage::LevelResource;
use mc_26_4_sys::net::minecraft::world::phys::{Vec2 as McVec2, Vec3 as McVec3};
use mocha_jvm::{JvmObject, mocha_bind, mocha_class, mocha_class_impl, mocha_native};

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

#[mocha_bind("java/lang/String")]
pub trait JStringExt {
    #[rename("startsWith")]
    fn starts_with(&self, prefix: String) -> bool;
    #[rename("toLowerCase")]
    fn to_lower_case(&self) -> String;
    #[rename("indexOf")]
    fn index_of(&self, sub: String) -> i32;
}

#[mocha_bind("java/lang/Object")]
pub trait JObjToString {
    #[rename("toString")]
    fn to_string(&self) -> String;
}

// ---------------------------------------------------------------------------
// Pure Rust native CLI handlers
// ---------------------------------------------------------------------------

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
#[allow(clippy::too_many_arguments)]
pub fn native_preview_pattern(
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
        false, // Pure visual sandbox preview — never damages entities or bypasses host gameplay
        caster_entity_id,
    ) {
        Ok((cast_id, gpu_segs)) => format!(
            "\u{00a7}a\u{2714} \u{00a7}fPreview \u{00a7}b{name} \u{00a7}8\u{2502} \u{00a7}7#{} \u{00b7} {gpu_segs} segs (no-damage)",
            cast_id.0
        ),
        Err(err) => format!("\u{00a7}c\u{2716} \u{00a7}fPreview failed \u{00a7}8\u{2502} \u{00a7}7{err}"),
    }
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_cli_overview() -> String {
    kiseki_mc_api::format_cli_overview()
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_spell_info(name: String) -> String {
    match kiseki_mc_api::spell_info_summary(&name) {
        Ok(summary) => summary,
        Err(err) => format!("\u{00a7}c\u{2716} \u{00a7}f{err}"),
    }
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_reload_finish(loaded: i32, elapsed_ns: i64) -> String {
    let t0 = Instant::now();
    let _ = kiseki_mc_api::reload_runtime_config();
    let total_ms = (elapsed_ns.max(0) as f64) / 1_000_000.0 + t0.elapsed().as_secs_f64() * 1000.0;
    format!(
        "\u{00a7}a\u{2714} \u{00a7}fReloaded \u{00a7}e{loaded} \u{00a7}7pattern(s) + config in \u{00a7}f{total_ms:.1}ms"
    )
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_clear_casts() -> String {
    let cleared = kiseki_mc_api::clear_all_casts_local();
    format!("\u{00a7}a\u{2714} \u{00a7}fCleared \u{00a7}e{cleared} \u{00a7}7active cast(s)")
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_watch_control(mode: i32, datapacks_dir: String) -> String {
    // mode: 0 = toggle, 1 = on, 2 = off
    let want_on = match mode {
        1 => true,
        2 => false,
        _ => !kiseki_mc_api::watcher::is_watching(),
    };
    if !want_on {
        let was_on = kiseki_mc_api::watcher::stop_watch();
        return if was_on {
            "\u{00a7}a\u{2714} \u{00a7}fWatch \u{00a7}7OFF".to_string()
        } else {
            "\u{00a7}7Watch is already OFF".to_string()
        };
    }
    match kiseki_mc_api::watcher::start_watch(&datapacks_dir) {
        Ok(summary) => format!(
            "\u{00a7}a\u{2714} \u{00a7}fWatch \u{00a7}aON \u{00a7}8\u{2502} \u{00a7}7OS-native ({summary})"
        ),
        Err(err) => format!("\u{00a7}c\u{2716} \u{00a7}fWatch failed \u{00a7}8\u{2502} \u{00a7}7{err}"),
    }
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_config_summary() -> String {
    kiseki_mc_api::config::format_config_summary(kiseki_mc_api::mod_config())
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_config_reload() -> String {
    let t0 = Instant::now();
    let _ = kiseki_mc_api::reload_runtime_config();
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    format!("\u{00a7}a\u{2714} \u{00a7}fReloaded \u{00a7}bconfig/kiseki-{{server,client}}.toml \u{00a7}7({ms:.1}ms)")
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiCommandNative")]
pub fn native_config_set(key: String, value: String) -> String {
    match kiseki_mc_api::set_runtime_config_key(&key, &value) {
        Ok(norm) => format!(
            "\u{00a7}a\u{2714} \u{00a7}fConfig \u{00a7}b{key} \u{00a7}8= \u{00a7}e{norm} \u{00a7}7(saved)"
        ),
        Err(err) => format!("\u{00a7}c\u{2716} \u{00a7}fConfig error \u{00a7}8\u{2502} \u{00a7}7{err}"),
    }
}

// ---------------------------------------------------------------------------
// JVM helpers: OP predicate, Component Supplier, Tab completion providers
// ---------------------------------------------------------------------------

#[mocha_class("dev/kiseki/mc/neoforge/KisekiLiteralSupplier", implements = [Supplier])]
pub struct KisekiLiteralSupplier {
    pub comp: Component,
}

#[mocha_class_impl]
impl KisekiLiteralSupplier {
    pub fn new(comp: Component) -> Self {
        Self { comp }
    }

    pub fn get(self) -> JvmObject {
        self.comp.cast::<JvmObject>()
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiPatternSuggestor", implements = [ServerOnlyCustomSuggestion])]
pub struct KisekiPatternSuggestor;

#[mocha_class_impl]
impl KisekiPatternSuggestor {
    pub fn new() -> Self {
        Self
    }

    pub fn generate(
        &self,
        _server: MinecraftServer,
        _ctx: CommandContext,
        builder: SuggestionsBuilder,
    ) -> CompletableFuture {
        let rem: String = SuggestionsBuilder::getRemainingLowerCase(builder);
        let n: i32 = kiseki_mc_api::native_pattern_name_count();
        let mut i: i32 = 0i32;
        while i < n {
            let name: String = kiseki_mc_api::native_pattern_name_at(i);
            let lower: String = JStringExt::to_lower_case(name.cast::<JStringExt>());
            if JStringExt::index_of(lower.cast::<JStringExt>(), rem) >= 0i32 {
                let _b: SuggestionsBuilder = SuggestionsBuilder::suggest(builder, name);
            }
            i = i + 1i32;
        }
        SuggestionsBuilder::buildFuture(builder)
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiConfigKeySuggestor", implements = [ServerOnlyCustomSuggestion])]
pub struct KisekiConfigKeySuggestor;

#[mocha_class_impl]
impl KisekiConfigKeySuggestor {
    pub fn new() -> Self {
        Self
    }

    pub fn generate(
        &self,
        _server: MinecraftServer,
        _ctx: CommandContext,
        builder: SuggestionsBuilder,
    ) -> CompletableFuture {
        let rem: String = SuggestionsBuilder::getRemainingLowerCase(builder);
        let n: i32 = kiseki_mc_api::native_config_key_count();
        let mut i: i32 = 0i32;
        while i < n {
            let key: String = kiseki_mc_api::native_config_key_at(i);
            let lower: String = JStringExt::to_lower_case(key.cast::<JStringExt>());
            if JStringExt::index_of(lower.cast::<JStringExt>(), rem) >= 0i32 {
                let _b: SuggestionsBuilder = SuggestionsBuilder::suggest(builder, key);
            }
            i = i + 1i32;
        }
        SuggestionsBuilder::buildFuture(builder)
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiCliReply")]
pub struct KisekiCliReply;

#[mocha_class_impl]
impl KisekiCliReply {
    /// Routes CLI messages to `sendFailure` (return `0`) when prefixed with `§c✖`, else `sendSuccess` (`1`).
    pub fn send(src: CommandSourceStack, msg: String) -> i32 {
        let comp: MutableComponent = Component::literal(msg);
        let c: Component = comp.cast::<Component>();
        if JStringExt::starts_with(msg.cast::<JStringExt>(), "\u{00a7}c\u{2716}") {
            CommandSourceStack::sendFailure(src, c);
            return 0i32;
        }
        let sup: KisekiLiteralSupplier = KisekiLiteralSupplier::new(c);
        CommandSourceStack::sendSuccess(src, sup.cast::<Supplier>(), false);
        1i32
    }

    /// Broadcasts any pending OS-native watcher reload notifications to connected players.
    pub fn flush_watch_notifications(server: MinecraftServer) {
        let mut guard: i32 = 0i32;
        while guard < 8i32 {
            let msg: String = kiseki_mc_api::native_watch_poll_message();
            if JStringExt::starts_with(msg.cast::<JStringExt>(), "\u{00a7}") {
                let comp: MutableComponent = Component::literal(msg);
                let plist: PlayerList = MinecraftServer::getPlayerList(server);
                PlayerList::broadcastSystemMessage(plist, comp.cast::<Component>(), false);
            } else {
                return;
            }
            guard = guard + 1i32;
        }
    }
}

// ---------------------------------------------------------------------------
// Brigadier command executors
// ---------------------------------------------------------------------------

#[mocha_class("dev/kiseki/mc/neoforge/KisekiPreviewCommand", implements = [Command])]
pub struct KisekiPreviewCommand;

#[mocha_class_impl]
impl KisekiPreviewCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let name: String = StringArgument::getString(ctx, "pattern");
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
        let slevel: ServerLevel = CommandSourceStack::getLevel(src);
        let dim_id: i32 =
            crate::common::combat::KisekiCombatTick::level_dim_id(slevel.cast::<Level>());
        let msg: String = native_preview_pattern(
            dim_id,
            name,
            McVec3::x(pos),
            McVec3::y(pos) + 1.5,
            McVec3::z(pos),
            McVec2::y(rot),
            McVec2::x(rot),
            caster_id,
        );
        KisekiCliReply::send(src, msg)
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiOverviewCommand", implements = [Command])]
pub struct KisekiOverviewCommand;

#[mocha_class_impl]
impl KisekiOverviewCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        KisekiCliReply::send(src, native_cli_overview())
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
        let name: String = StringArgument::getString(ctx, "pattern");
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        KisekiCliReply::send(src, native_spell_info(name))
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
        let loaded: i32 =
            KisekiResourceLoader::reload_from_server(CommandSourceStack::getServer(src));
        KisekiCliReply::send(src, native_reload_finish(loaded, 0i64))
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
        KisekiCliReply::send(src, native_clear_casts())
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiWatchCommand", implements = [Command])]
pub struct KisekiWatchCommand {
    pub mode: i32,
}

#[mocha_class_impl]
impl KisekiWatchCommand {
    pub fn new(mode: i32) -> Self {
        Self { mode }
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        let server: MinecraftServer = CommandSourceStack::getServer(src);
        let dp_path: JPath = MinecraftServer::getWorldPath(server, LevelResource::DATAPACK_DIR());
        let dp_str: String = JObjToString::to_string(dp_path.cast::<JObjToString>());
        KisekiCliReply::send(src, native_watch_control(self.mode, dp_str))
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiConfigShowCommand", implements = [Command])]
pub struct KisekiConfigShowCommand;

#[mocha_class_impl]
impl KisekiConfigShowCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        KisekiCliReply::send(src, native_config_summary())
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiConfigReloadCommand", implements = [Command])]
pub struct KisekiConfigReloadCommand;

#[mocha_class_impl]
impl KisekiConfigReloadCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        KisekiCliReply::send(src, native_config_reload())
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiConfigSetCommand", implements = [Command])]
pub struct KisekiConfigSetCommand;

#[mocha_class_impl]
impl KisekiConfigSetCommand {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self, ctx: CommandContext) -> i32 {
        let key: String = StringArgument::getString(ctx, "key");
        let val: String = StringArgument::getString(ctx, "value");
        let src: CommandSourceStack = CommandContext::getSource(ctx).cast::<CommandSourceStack>();
        KisekiCliReply::send(src, native_config_set(key, val))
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
        let op_req: PermissionCheck_Require =
            PermissionCheck_Require::new(Permissions::COMMANDS_GAMEMASTER());
        let op_chk: PermissionProviderCheck =
            Commands::hasPermission(op_req.cast::<PermissionCheck>());
        let _req: ArgumentBuilder =
            ArgumentBuilder::requires(root_ab, op_chk.cast::<Predicate>());
        let _root_exec: ArgumentBuilder = ArgumentBuilder::executes(
            root_ab,
            KisekiOverviewCommand::new().cast::<Command>(),
        );

        let pat_sug: SuggestionProvider = CustomSuggestion::toBrigadier(
            KisekiPatternSuggestor::new().cast::<CustomSuggestion>(),
        );
        let cfg_sug: SuggestionProvider = CustomSuggestion::toBrigadier(
            KisekiConfigKeySuggestor::new().cast::<CustomSuggestion>(),
        );

        // /kiseki preview <pattern>
        let preview_arg: RequiredArgumentBuilder =
            Commands::argument("pattern", StringArgument::greedyString());
        let _ps: RequiredArgumentBuilder = RequiredArgumentBuilder::suggests(preview_arg, pat_sug);
        let _pe: ArgumentBuilder = ArgumentBuilder::executes(
            preview_arg.cast::<ArgumentBuilder>(),
            KisekiPreviewCommand::new().cast::<Command>(),
        );
        let preview_lit: LiteralArgumentBuilder = Commands::literal("preview");
        let _pt: ArgumentBuilder = ArgumentBuilder::then(
            preview_lit.cast::<ArgumentBuilder>(),
            preview_arg.cast::<ArgumentBuilder>(),
        );
        let _r0: ArgumentBuilder = ArgumentBuilder::then(root_ab, preview_lit.cast::<ArgumentBuilder>());

        // /kiseki clear
        let _r1: ArgumentBuilder = ArgumentBuilder::then(
            root_ab,
            ArgumentBuilder::executes(
                Commands::literal("clear").cast::<ArgumentBuilder>(),
                KisekiClearCommand::new().cast::<Command>(),
            ),
        );

        // /kiseki info [pattern]
        let info_arg: RequiredArgumentBuilder =
            Commands::argument("pattern", StringArgument::greedyString());
        let _is: RequiredArgumentBuilder = RequiredArgumentBuilder::suggests(info_arg, pat_sug);
        let _ie: ArgumentBuilder = ArgumentBuilder::executes(
            info_arg.cast::<ArgumentBuilder>(),
            KisekiInfoCommand::new().cast::<Command>(),
        );
        let info_lit: LiteralArgumentBuilder = Commands::literal("info");
        let _ie0: ArgumentBuilder = ArgumentBuilder::executes(
            info_lit.cast::<ArgumentBuilder>(),
            KisekiOverviewCommand::new().cast::<Command>(),
        );
        let _it: ArgumentBuilder = ArgumentBuilder::then(
            info_lit.cast::<ArgumentBuilder>(),
            info_arg.cast::<ArgumentBuilder>(),
        );
        let _r2: ArgumentBuilder = ArgumentBuilder::then(root_ab, info_lit.cast::<ArgumentBuilder>());

        // /kiseki reload
        let _r3: ArgumentBuilder = ArgumentBuilder::then(
            root_ab,
            ArgumentBuilder::executes(
                Commands::literal("reload").cast::<ArgumentBuilder>(),
                KisekiReloadCommand::new().cast::<Command>(),
            ),
        );

        // /kiseki watch [on | off]
        let watch_lit: LiteralArgumentBuilder = Commands::literal("watch");
        let watch_ab: ArgumentBuilder = watch_lit.cast::<ArgumentBuilder>();
        let _w0: ArgumentBuilder = ArgumentBuilder::executes(
            watch_ab,
            KisekiWatchCommand::new(0i32).cast::<Command>(),
        );
        let _w1: ArgumentBuilder = ArgumentBuilder::then(
            watch_ab,
            ArgumentBuilder::executes(
                Commands::literal("on").cast::<ArgumentBuilder>(),
                KisekiWatchCommand::new(1i32).cast::<Command>(),
            ),
        );
        let _w2: ArgumentBuilder = ArgumentBuilder::then(
            watch_ab,
            ArgumentBuilder::executes(
                Commands::literal("off").cast::<ArgumentBuilder>(),
                KisekiWatchCommand::new(2i32).cast::<Command>(),
            ),
        );
        let _r4: ArgumentBuilder = ArgumentBuilder::then(root_ab, watch_ab);

        // /kiseki config [reload | set <key> <value>]
        let cfg_lit: LiteralArgumentBuilder = Commands::literal("config");
        let cfg_ab: ArgumentBuilder = cfg_lit.cast::<ArgumentBuilder>();
        let _cf0: ArgumentBuilder = ArgumentBuilder::executes(
            cfg_ab,
            KisekiConfigShowCommand::new().cast::<Command>(),
        );
        let _cf1: ArgumentBuilder = ArgumentBuilder::then(
            cfg_ab,
            ArgumentBuilder::executes(
                Commands::literal("reload").cast::<ArgumentBuilder>(),
                KisekiConfigReloadCommand::new().cast::<Command>(),
            ),
        );
        let key_arg: RequiredArgumentBuilder = Commands::argument("key", StringArgument::word());
        let _ks: RequiredArgumentBuilder = RequiredArgumentBuilder::suggests(key_arg, cfg_sug);
        let val_arg: RequiredArgumentBuilder =
            Commands::argument("value", StringArgument::greedyString());
        let _ve: ArgumentBuilder = ArgumentBuilder::executes(
            val_arg.cast::<ArgumentBuilder>(),
            KisekiConfigSetCommand::new().cast::<Command>(),
        );
        let _kt: ArgumentBuilder = ArgumentBuilder::then(
            key_arg.cast::<ArgumentBuilder>(),
            val_arg.cast::<ArgumentBuilder>(),
        );
        let set_lit: LiteralArgumentBuilder = Commands::literal("set");
        let _st: ArgumentBuilder = ArgumentBuilder::then(
            set_lit.cast::<ArgumentBuilder>(),
            key_arg.cast::<ArgumentBuilder>(),
        );
        let _cf2: ArgumentBuilder = ArgumentBuilder::then(cfg_ab, set_lit.cast::<ArgumentBuilder>());
        let _r5: ArgumentBuilder = ArgumentBuilder::then(root_ab, cfg_ab);

        let _node: LiteralCommandNode = CommandDispatcher::register(dispatcher, root);
    }
}
