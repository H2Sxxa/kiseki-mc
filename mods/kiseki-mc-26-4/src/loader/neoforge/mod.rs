//! NeoForge 26.4 entrypoint (`@Mod("kiseki")`) and event subscribers.

pub mod network;

use crate::common::combat::KisekiCombatTick;
use crate::common::commands::{KisekiCommandRegistrar, TypedHandleExt};
use crate::common::renderer::KisekiRenderBridge;
use kiseki_mc_api::{KisekiBridge, KisekiSharedState};
use mc_26_4_neoforge_sys::com::mojang::renderpearl::api::commands::RenderPass;
use mc_26_4_neoforge_sys::net::minecraft::client::renderer::state::level::LevelRenderState;
use mc_26_4_neoforge_sys::net::minecraft::server::level::ServerLevel;
use mc_26_4_neoforge_sys::net::minecraft::world::level::{Level, LevelAccessor};
use mc_26_4_neoforge_sys::net::neoforged::bus::api::SubscribeEvent;
use mc_26_4_neoforge_sys::net::neoforged::fml::common::{EventBusSubscriber, Mod};
use mc_26_4_neoforge_sys::net::neoforged::neoforge::client::event::{
    RenderLevelStageEvent, RenderLevelStageEvent_AfterWeather,
};
use mc_26_4_neoforge_sys::net::neoforged::neoforge::event::RegisterCommandsEvent;
use mc_26_4_neoforge_sys::net::neoforged::neoforge::event::level::block::BreakBlockEvent;
use mc_26_4_neoforge_sys::net::neoforged::neoforge::event::level::{
    BlockEvent, BlockEvent_EntityPlaceEvent, LevelEvent, LevelEvent_Load, LevelEvent_Unload,
};
use mc_26_4_neoforge_sys::net::neoforged::neoforge::event::tick::{
    LevelTickEvent, LevelTickEvent_Post,
};
use mc_26_4_neoforge_sys::net::neoforged::neoforge::network::event::RegisterPayloadHandlersEvent;
use mc_26_4_neoforge_sys::org::joml::{Matrix4f, Matrix4fc};
use mocha_jvm::__private::AnnotationValue;
use mocha_jvm::{JvmObject, mocha_class, mocha_class_impl};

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

/// NeoForge common/server event subscriber class compiled directly to JVM bytecode.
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
        KisekiCommandRegistrar::register_dispatcher(RegisterCommandsEvent::getDispatcher(event));
    }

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
        if !KisekiSharedState::enabled() {
            return;
        }
        let base: BlockEvent = event.cast::<BlockEvent>();
        let lvl_acc: LevelAccessor = BlockEvent::getLevel(base);
        let lvl_obj: JvmObject = lvl_acc.cast::<JvmObject>();
        if lvl_obj.is_instance::<ServerLevel>() {
            KisekiCombatTick::on_block_break_direct(
                lvl_obj.cast::<Level>(),
                BlockEvent::getPos(base),
            );
        }
    }

    #[annotate(SubscribeEvent {
        priority: None,
        receiveCanceled: None,
    })]
    pub fn on_block_place(event: BlockEvent_EntityPlaceEvent) {
        if !KisekiSharedState::enabled() {
            return;
        }
        let base: BlockEvent = event.cast::<BlockEvent>();
        let lvl_acc: LevelAccessor = BlockEvent::getLevel(base);
        let lvl_obj: JvmObject = lvl_acc.cast::<JvmObject>();
        if lvl_obj.is_instance::<ServerLevel>() {
            KisekiCombatTick::on_block_place_direct(
                lvl_obj.cast::<Level>(),
                BlockEvent::getPos(base),
                BlockEvent::getState(base),
            );
        }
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
    pub fn on_level_unload(event: LevelEvent_Unload) {
        let base: LevelEvent = event.cast::<LevelEvent>();
        let lvl_acc: LevelAccessor = LevelEvent::getLevel(base);
        let lvl_obj: JvmObject = lvl_acc.cast::<JvmObject>();
        if lvl_obj.is_instance::<ServerLevel>() {
            KisekiCombatTick::on_server_level_unload_direct(lvl_obj.cast::<Level>());
        }
    }

    #[annotate(SubscribeEvent {
        priority: None,
        receiveCanceled: None,
    })]
    pub fn on_level_tick(event: LevelTickEvent_Post) {
        if !KisekiSharedState::enabled() {
            return;
        }
        let base_ev: LevelTickEvent = event.cast::<LevelTickEvent>();
        let base_level: Level = LevelTickEvent::getLevel(base_ev);
        let lvl_obj: JvmObject = base_level.cast::<JvmObject>();
        if lvl_obj.is_instance::<ServerLevel>() {
            let level: ServerLevel = lvl_obj.cast::<ServerLevel>();
            let dim_id: i32 = KisekiCombatTick::on_server_level_tick_core(level, base_level);
            network::KisekiNetwork::broadcast_pending_packets(level, dim_id);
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
                let base_ev: RenderLevelStageEvent = event.cast::<RenderLevelStageEvent>();
                let level_state: LevelRenderState =
                    RenderLevelStageEvent::getLevelRenderState(base_ev);
                let pass: RenderPass = RenderLevelStageEvent_AfterWeather::getRenderPass(event);
                let mv_fc: Matrix4fc = RenderLevelStageEvent::getModelViewMatrix(base_ev);
                let mv_mat: Matrix4f = Matrix4f::new_2(mv_fc);
                KisekiRenderBridge::render_into_pass(level_state, pass, mv_mat);
            }
        }
    }
}
