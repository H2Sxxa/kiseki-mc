//! Pure Minecraft 26.4+ NeoForge runtime adapter for the Kiseki Library Mod.
//!
//! All loader-agnostic Java Modder APIs (`dev.kiseki.api.*`) and internal FFM runtime
//! bridges (`dev.kiseki.internal.*`) live in `kiseki-mc-api` and are automatically
//! discovered by `mocha_jvm::export!()` and packed into `kiseki-mc-neoforge-26.4.jar`.

pub mod combat;
pub mod commands;
pub mod fabric;
pub mod network;
pub mod renderer;

use kiseki_mc_api::{KisekiBridge, KisekiSharedState};
use mc_26_4_neoforge_sys::net::neoforged::bus::api::SubscribeEvent;
use mc_26_4_neoforge_sys::net::neoforged::fml::common::{EventBusSubscriber, Mod};
use mc_26_4_neoforge_sys::net::neoforged::neoforge::client::event::RenderLevelStageEvent_AfterWeather;
use mc_26_4_neoforge_sys::net::neoforged::neoforge::event::RegisterCommandsEvent;
use mc_26_4_neoforge_sys::net::neoforged::neoforge::event::level::block::BreakBlockEvent;
use mc_26_4_neoforge_sys::net::neoforged::neoforge::event::level::{
    BlockEvent_EntityPlaceEvent, LevelEvent_Load, LevelEvent_Unload,
};
use mc_26_4_neoforge_sys::net::neoforged::neoforge::event::tick::LevelTickEvent_Post;
use mc_26_4_neoforge_sys::net::neoforged::neoforge::network::event::RegisterPayloadHandlersEvent;
use mocha_jvm::__private::AnnotationValue;
use mocha_jvm::{mocha_class, mocha_class_impl};

mocha_jvm::export!();

/// NeoForge mod entrypoint (`@Mod("kiseki")`).
#[mocha_class("dev/kiseki/mc/neoforge/KisekiNeoForgeMod")]
#[annotate(Mod {
    value: "kiseki",
    dist: None,
    depends: None,
})]
pub struct KisekiNeoForgeMod;

#[mocha_class_impl]
impl KisekiNeoForgeMod {
    pub fn new() -> Self {
        KisekiBridge::on_loader_init("neoforge");
        Self
    }
}

/// NeoForge event subscriber class compiled directly to JVM bytecode.
#[mocha_class("dev/kiseki/mc/neoforge/KisekiNeoForgeEvents")]
#[annotate(EventBusSubscriber {
    value: None,
    modid: Some("kiseki"),
})]
pub struct KisekiNeoForgeEvents;

#[mocha_class_impl]
impl KisekiNeoForgeEvents {
    #[annotate(SubscribeEvent {
        priority: None,
        receiveCanceled: None,
    })]
    pub fn on_register_commands(event: RegisterCommandsEvent) {
        commands::KisekiCommandRegistrar::register(event);
    }

    #[annotate(SubscribeEvent {
        priority: None,
        receiveCanceled: None,
    })]
    pub fn on_level_load(_event: LevelEvent_Load) {}

    #[annotate(SubscribeEvent {
        priority: None,
        receiveCanceled: None,
    })]
    pub fn on_register_payloads(event: RegisterPayloadHandlersEvent) {
        network::KisekiNetwork::on_register_payloads(event);
    }

    #[annotate(SubscribeEvent {
        priority: None,
        receiveCanceled: None,
    })]
    pub fn on_block_break(event: BreakBlockEvent) {
        if KisekiSharedState::enabled() {
            combat::KisekiCombatTick::on_block_break(event);
        }
    }

    #[annotate(SubscribeEvent {
        priority: None,
        receiveCanceled: None,
    })]
    pub fn on_block_place(event: BlockEvent_EntityPlaceEvent) {
        if KisekiSharedState::enabled() {
            combat::KisekiCombatTick::on_block_place(event);
        }
    }

    #[annotate(SubscribeEvent {
        priority: None,
        receiveCanceled: None,
    })]
    pub fn on_level_unload(event: LevelEvent_Unload) {
        combat::KisekiCombatTick::on_level_unload(event);
    }

    #[annotate(SubscribeEvent {
        priority: None,
        receiveCanceled: None,
    })]
    pub fn on_level_tick(event: LevelTickEvent_Post) {
        if KisekiSharedState::enabled() {
            combat::KisekiCombatTick::on_level_tick(event);
        }
    }
}

/// Client-only NeoForge event subscriber (`Dist.CLIENT`), never loaded on Dedicated Servers.
#[mocha_class("dev/kiseki/mc/neoforge/KisekiClientEvents")]
#[annotate(EventBusSubscriber {
    value: Some(AnnotationValue::Array(vec![AnnotationValue::Enum {
        type_descriptor: "Lnet/neoforged/api/distmarker/Dist;".to_owned(),
        const_name: "CLIENT".to_owned(),
    }])),
    modid: Some("kiseki"),
})]
pub struct KisekiClientEvents;

#[mocha_class_impl]
impl KisekiClientEvents {
    #[annotate(SubscribeEvent {
        priority: None,
        receiveCanceled: None,
    })]
    pub fn on_render_level(event: RenderLevelStageEvent_AfterWeather) {
        if KisekiSharedState::enabled() {
            if KisekiSharedState::client_active_casts() > 0 {
                renderer::KisekiRenderBridge::on_render_level(event);
            }
        }
    }
}
