//! Pure JVM bytecode Fabric 26.4 adapter (`ModInitializer` + `ClientModInitializer`).
//!
//! Reuses 100% of `kiseki-mc-core`, `kiseki-mc-api`, `KisekiRenderBridge`, `KisekiCombatTick`,
//! `KisekiCommandRegistrar`, and `KisekiSyncPayload`/`KisekiSyncCodec` inside the same
//! universal JAR as NeoForge 26.4.

use crate::common::combat::{JUtilList, KisekiCombatTick};
use crate::common::commands::{KisekiCommandRegistrar, TypedHandleExt};
use crate::common::network::{KisekiSyncCodec, KisekiSyncPayload};
use crate::common::renderer::KisekiRenderBridge;
use kiseki_mc_api::{KisekiBridge, KisekiSharedState};
use mc_26_4_fabric_sys::net::fabricmc::api::{ClientModInitializer, ModInitializer};
use mc_26_4_fabric_sys::net::fabricmc::fabric::api::client::networking::v1::{
    ClientPlayNetworking, ClientPlayNetworking_Context, ClientPlayNetworking_PlayPayloadHandler,
};
use mc_26_4_fabric_sys::net::fabricmc::fabric::api::client::rendering::v1::level::{
    AbstractLevelRenderContext, LevelRenderEvents, LevelRenderEvents_AfterTranslucentFeatures,
    LevelRenderPassRenderContext, LevelTranslucentRenderContext,
};
use mc_26_4_fabric_sys::net::fabricmc::fabric::api::command::v2::CommandRegistrationCallback;
use mc_26_4_fabric_sys::net::fabricmc::fabric::api::event::Event as FabricEvent;
use mc_26_4_fabric_sys::net::fabricmc::fabric::api::event::lifecycle::v1::{
    ServerTickEvents, ServerTickEvents_EndLevelTick,
};
use mc_26_4_fabric_sys::net::fabricmc::fabric::api::event::player::{
    PlayerBlockBreakEvents, PlayerBlockBreakEvents_After,
};
use mc_26_4_fabric_sys::net::fabricmc::fabric::api::networking::v1::{
    PayloadTypeRegistry, ServerPlayNetworking,
};
use mc_26_4_fabric_sys::net::minecraft::network::codec::StreamCodec as FabricStreamCodec;
use mc_26_4_fabric_sys::net::minecraft::network::protocol::common::custom::{
    CustomPacketPayload as FabricCustomPayload,
    CustomPacketPayload_Type as FabricCustomPayloadType,
};
use mc_26_4_fabric_sys::net::minecraft::server::level::{
    ServerLevel as FabricServerLevel, ServerPlayer as FabricServerPlayer,
};
use mc_26_4_neoforge_sys::com::mojang::blaze3d::systems::RenderSystem;
use mc_26_4_neoforge_sys::com::mojang::brigadier::CommandDispatcher;
use mc_26_4_neoforge_sys::com::mojang::renderpearl::api::commands::RenderPass;
use mc_26_4_neoforge_sys::java::util::List as JList;
use mc_26_4_neoforge_sys::net::minecraft::client::renderer::state::level::LevelRenderState;
use mc_26_4_neoforge_sys::net::minecraft::core::BlockPos;
use mc_26_4_neoforge_sys::net::minecraft::server::level::ServerLevel;
use mc_26_4_neoforge_sys::net::minecraft::world::level::Level;
use mc_26_4_neoforge_sys::org::joml::Matrix4f;
use mocha_jvm::{Array, JvmObject, mocha_class, mocha_class_impl};

/// Fabric `CommandRegistrationCallback` forwarding to the shared Brigadier `/kiseki` tree.
#[mocha_class("dev/kiseki/mc/fabric/KisekiFabricCommandCb", implements = [CommandRegistrationCallback])]
pub struct KisekiFabricCommandCb;

#[mocha_class_impl]
impl KisekiFabricCommandCb {
    pub fn new() -> Self {
        Self
    }

    pub fn register(
        &self,
        dispatcher: JvmObject,
        _registry_access: JvmObject,
        _environment: JvmObject,
    ) {
        KisekiCommandRegistrar::register_dispatcher(dispatcher.cast::<CommandDispatcher>());
    }
}

/// Fabric `ServerTickEvents.EndLevelTick` running shared combat/voxel tick + `ServerPlayNetworking`.
#[mocha_class("dev/kiseki/mc/fabric/KisekiFabricLevelTickCb", implements = [ServerTickEvents_EndLevelTick])]
pub struct KisekiFabricLevelTickCb;

#[mocha_class_impl]
impl KisekiFabricLevelTickCb {
    pub fn new() -> Self {
        Self
    }

    #[rename("onEndTick")]
    pub fn on_end_tick(&self, raw_level: FabricServerLevel) {
        if !KisekiSharedState::enabled() {
            return;
        }
        let level: ServerLevel = raw_level.cast::<ServerLevel>();
        let base_level: Level = level.cast::<Level>();
        let dim_id: i32 = KisekiCombatTick::on_server_level_tick_core(level, base_level);

        let pkt_count: i32 = kiseki_mc_api::native_outbound_packet_count(dim_id);
        if pkt_count <= 0i32 {
            return;
        }
        let raw_players: JList = ServerLevel::players(level);
        let players: JUtilList = raw_players.cast::<JUtilList>();
        let player_count: i32 = JUtilList::size(players);

        let mut p_idx: i32 = 0i32;
        while p_idx < pkt_count {
            let bytes: Array<i8> =
                kiseki_mc_api::native_pop_outbound_packet(dim_id).cast::<Array::<i8>>();
            if player_count > 0i32 {
                let payload: FabricCustomPayload =
                    KisekiSyncPayload::new(bytes).cast::<FabricCustomPayload>();
                let mut u_idx: i32 = 0i32;
                while u_idx < player_count {
                    let player: FabricServerPlayer =
                        JUtilList::get(players, u_idx).cast::<FabricServerPlayer>();
                    ServerPlayNetworking::send(player, payload);
                    u_idx = u_idx + 1i32;
                }
            }
            p_idx = p_idx + 1i32;
        }
    }
}

/// Fabric `PlayerBlockBreakEvents.After` staging block removals into the dimension's voxel snapshot.
#[mocha_class("dev/kiseki/mc/fabric/KisekiFabricBlockBreakCb", implements = [PlayerBlockBreakEvents_After])]
pub struct KisekiFabricBlockBreakCb;

#[mocha_class_impl]
impl KisekiFabricBlockBreakCb {
    pub fn new() -> Self {
        Self
    }

    #[rename("afterBlockBreak")]
    pub fn after_block_break(
        &self,
        raw_level: JvmObject,
        _player: JvmObject,
        raw_pos: JvmObject,
        _state: JvmObject,
        _block_entity: JvmObject,
    ) {
        if KisekiSharedState::enabled() {
            KisekiCombatTick::on_block_break_direct(
                raw_level.cast::<Level>(),
                raw_pos.cast::<BlockPos>(),
            );
        }
    }
}

/// Fabric `ClientPlayNetworking.PlayPayloadHandler` feeding `kiseki:sync` bytes into `ClientScheduler`.
#[mocha_class("dev/kiseki/mc/fabric/KisekiFabricPayloadReceiver", implements = [ClientPlayNetworking_PlayPayloadHandler])]
pub struct KisekiFabricPayloadReceiver;

#[mocha_class_impl]
impl KisekiFabricPayloadReceiver {
    pub fn new() -> Self {
        Self
    }

    pub fn receive(
        &self,
        raw_payload: FabricCustomPayload,
        _ctx: ClientPlayNetworking_Context,
    ) {
        let payload: KisekiSyncPayload = raw_payload.cast::<KisekiSyncPayload>();
        let _rc: i32 =
            kiseki_mc_api::native_client_apply_sync_packet(payload.data.cast::<Vec::<u8>>());
    }
}

/// Fabric `LevelRenderEvents.AfterTranslucentFeatures` driving the shared RenderPearl 3-pass renderer.
#[mocha_class("dev/kiseki/mc/fabric/KisekiFabricRenderCb", implements = [LevelRenderEvents_AfterTranslucentFeatures])]
pub struct KisekiFabricRenderCb;

#[mocha_class_impl]
impl KisekiFabricRenderCb {
    pub fn new() -> Self {
        Self
    }

    #[rename("afterTranslucentFeatures")]
    pub fn after_translucent_features(&self, ctx: LevelTranslucentRenderContext) {
        if !KisekiSharedState::enabled() || KisekiSharedState::client_active_casts() <= 0i32 {
            return;
        }
        let abs_ctx: AbstractLevelRenderContext = ctx.cast::<AbstractLevelRenderContext>();
        let pass_ctx: LevelRenderPassRenderContext = ctx.cast::<LevelRenderPassRenderContext>();
        let level_state: LevelRenderState =
            AbstractLevelRenderContext::levelState(abs_ctx).cast::<LevelRenderState>();
        let pass: RenderPass =
            LevelRenderPassRenderContext::renderPass(pass_ctx).cast::<RenderPass>();
        let mv_mat: Matrix4f = RenderSystem::getModelViewMatrixCopy();
        KisekiRenderBridge::render_into_pass(level_state, pass, mv_mat);
    }
}

/// Fabric common entrypoint (`fabric.mod.json` -> `entrypoints.main`).
#[mocha_class("dev/kiseki/mc/fabric/KisekiFabricMod", implements = [ModInitializer])]
pub struct KisekiFabricMod;

#[mocha_class_impl]
impl KisekiFabricMod {
    pub fn new() -> Self {
        Self
    }

    #[rename("onInitialize")]
    pub fn on_initialize(&self) {
        KisekiBridge::on_loader_init("fabric");

        let reg: PayloadTypeRegistry = PayloadTypeRegistry::clientboundPlay();
        let ptype: FabricCustomPayloadType =
            KisekiSyncPayload::get_type().cast::<FabricCustomPayloadType>();
        let codec: FabricStreamCodec = KisekiSyncCodec::new().cast::<FabricStreamCodec>();
        let _registered: JvmObject = PayloadTypeRegistry::register(reg, ptype, codec).cast::<JvmObject>();

        FabricEvent::register(
            CommandRegistrationCallback::EVENT(),
            KisekiFabricCommandCb::new().cast::<JvmObject>(),
        );
        FabricEvent::register(
            ServerTickEvents::END_LEVEL_TICK(),
            KisekiFabricLevelTickCb::new().cast::<JvmObject>(),
        );
        FabricEvent::register(
            PlayerBlockBreakEvents::AFTER(),
            KisekiFabricBlockBreakCb::new().cast::<JvmObject>(),
        );
    }
}

/// Fabric client entrypoint (`fabric.mod.json` -> `entrypoints.client`).
#[mocha_class("dev/kiseki/mc/fabric/KisekiFabricClientMod", implements = [ClientModInitializer])]
pub struct KisekiFabricClientMod;

#[mocha_class_impl]
impl KisekiFabricClientMod {
    pub fn new() -> Self {
        Self
    }

    #[rename("onInitializeClient")]
    pub fn on_initialize_client(&self) {
        let ptype: FabricCustomPayloadType =
            KisekiSyncPayload::get_type().cast::<FabricCustomPayloadType>();
        let _ok: bool = ClientPlayNetworking::registerGlobalReceiver(
            ptype,
            KisekiFabricPayloadReceiver::new().cast::<ClientPlayNetworking_PlayPayloadHandler>(),
        );
        FabricEvent::register(
            LevelRenderEvents::AFTER_TRANSLUCENT_FEATURES(),
            KisekiFabricRenderCb::new().cast::<JvmObject>(),
        );
    }
}
