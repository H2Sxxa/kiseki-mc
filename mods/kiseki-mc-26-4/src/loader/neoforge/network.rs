//! NeoForge 26.4 networking handler (`IPayloadHandler`) and dimension packet broadcaster.

use crate::common::commands::TypedHandleExt;
use crate::common::network::{KisekiSyncCodec, KisekiSyncPayload};
use mc_26_4_sys::net::minecraft::network::codec::StreamCodec;
use mc_26_4_sys::net::minecraft::network::protocol::common::custom::CustomPacketPayload;
use mc_26_4_sys::net::minecraft::server::level::ServerLevel;
use mocha_jvm::{Array, mocha_class, mocha_class_impl};
use neoforge_26_4_sys::net::neoforged::neoforge::network::PacketDistributor;
use neoforge_26_4_sys::net::neoforged::neoforge::network::event::RegisterPayloadHandlersEvent;
use neoforge_26_4_sys::net::neoforged::neoforge::network::handling::{
    IPayloadContext, IPayloadHandler,
};
use neoforge_26_4_sys::net::neoforged::neoforge::network::registration::PayloadRegistrar;

/// Client-side `IPayloadHandler<KisekiSyncPayload>` feeding `SyncPacket` bytes into `ClientScheduler`.
#[mocha_class("dev/kiseki/mc/neoforge/KisekiSyncHandler", implements = [IPayloadHandler])]
pub struct KisekiSyncHandler;

#[mocha_class_impl]
impl KisekiSyncHandler {
    pub fn new() -> Self {
        Self
    }

    pub fn handle(&self, raw_payload: CustomPacketPayload, _ctx: IPayloadContext) {
        let payload: KisekiSyncPayload = raw_payload.cast::<KisekiSyncPayload>();
        let _rc: i32 =
            kiseki_mc_api::native_client_apply_sync_packet(payload.data.cast::<Vec::<u8>>());
    }
}

/// NeoForge 26.4 payload registrar and server-to-client packet broadcaster.
#[mocha_class("dev/kiseki/mc/neoforge/KisekiNetwork")]
pub struct KisekiNetwork;

#[mocha_class_impl]
impl KisekiNetwork {
    pub fn on_register_payloads(event: RegisterPayloadHandlersEvent) {
        let base_reg: PayloadRegistrar = RegisterPayloadHandlersEvent::registrar(event, "1");
        // Mark `kiseki:sync` optional so Fabric clients (which register the identical `kiseki:sync`
        // channel via vanilla `minecraft:register`) and vanilla clients can join NeoForge hosts.
        let registrar: PayloadRegistrar = PayloadRegistrar::optional(base_reg);
        let codec: StreamCodec = KisekiSyncCodec::new().cast::<StreamCodec>();
        let handler: IPayloadHandler = KisekiSyncHandler::new().cast::<IPayloadHandler>();
        let _reg: PayloadRegistrar =
            PayloadRegistrar::playToClient(registrar, KisekiSyncPayload::get_type(), codec, handler);
    }

    pub fn broadcast_pending_packets(level: ServerLevel, dim_id: i32) {
        let count: i32 = kiseki_mc_api::native_outbound_packet_count(dim_id);
        if count <= 0i32 {
            return;
        }
        let empty_extra: Array<CustomPacketPayload> = Array::<CustomPacketPayload>::new(0i32);
        let mut i: i32 = 0i32;
        while i < count {
            let bytes: Array<i8> =
                kiseki_mc_api::native_pop_outbound_packet(dim_id).cast::<Array::<i8>>();
            let payload: CustomPacketPayload =
                KisekiSyncPayload::new(bytes).cast::<CustomPacketPayload>();
            PacketDistributor::sendToPlayersInDimension(level, payload, empty_extra);
            i = i + 1i32;
        }
    }
}
