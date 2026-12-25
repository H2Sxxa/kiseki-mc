//! Pure JVM bytecode NeoForge 26.4 multiplayer networking (`kiseki:sync` `CustomPacketPayload`).
//!
//! Broadcasts compact binary `kiseki_mc_core::SyncPacket` frames (`EnterCast`, `ClockSync`,
//! `CastControl`, `LeaveCast`) from the server to all players in the dimension via
//! `PacketDistributor.sendToPlayersInDimension(...)`. Clients decode the payload and feed it
//! directly into `ClientScheduler::apply_packet_bytes`.

use crate::commands::TypedHandleExt;
use mc_26_4_neoforge_sys::net::minecraft::network::FriendlyByteBuf;
use mc_26_4_neoforge_sys::net::minecraft::network::codec::StreamCodec;
use mc_26_4_neoforge_sys::net::minecraft::network::protocol::common::custom::{
    CustomPacketPayload, CustomPacketPayload_Type,
};
use mc_26_4_neoforge_sys::net::minecraft::resources::Identifier;
use mc_26_4_neoforge_sys::net::minecraft::server::level::ServerLevel;
use mc_26_4_neoforge_sys::net::neoforged::neoforge::network::PacketDistributor;
use mc_26_4_neoforge_sys::net::neoforged::neoforge::network::event::RegisterPayloadHandlersEvent;
use mc_26_4_neoforge_sys::net::neoforged::neoforge::network::handling::{
    IPayloadContext, IPayloadHandler,
};
use mc_26_4_neoforge_sys::net::neoforged::neoforge::network::registration::PayloadRegistrar;
use mocha_jvm::{Array, JvmObject, JvmStatic, mocha_class, mocha_class_impl};

/// `CustomPacketPayload` carrying one binary-encoded `kiseki_mc_core::SyncPacket`.
#[mocha_class("dev/kiseki/mc/neoforge/KisekiSyncPayload", implements = [CustomPacketPayload])]
pub struct KisekiSyncPayload {
    pub data: Array<i8>,
}

#[mocha_class_impl]
impl KisekiSyncPayload {
    pub const TYPE: JvmStatic<CustomPacketPayload_Type> = JvmStatic::new();
    pub const TYPE_INIT: JvmStatic<bool> = JvmStatic::new();

    pub fn get_type() -> CustomPacketPayload_Type {
        if !Self::TYPE_INIT.get() {
            let id: Identifier = Identifier::fromNamespaceAndPath("kiseki", "sync");
            Self::TYPE.set(CustomPacketPayload_Type::new(id));
            Self::TYPE_INIT.set(true);
        }
        Self::TYPE.get()
    }

    pub fn new(data: Array<i8>) -> Self {
        Self { data }
    }

    #[rename("type")]
    pub fn payload_type(&self) -> CustomPacketPayload_Type {
        Self::get_type()
    }
}

/// `StreamCodec<FriendlyByteBuf, KisekiSyncPayload>` compiled directly to JVM bytecode.
#[mocha_class("dev/kiseki/mc/neoforge/KisekiSyncCodec", implements = [StreamCodec])]
pub struct KisekiSyncCodec;

#[mocha_class_impl]
impl KisekiSyncCodec {
    pub fn new() -> Self {
        Self
    }

    pub fn decode(&self, raw_buf: JvmObject) -> JvmObject {
        let buf: FriendlyByteBuf = raw_buf.cast::<FriendlyByteBuf>();
        let bytes: Array<i8> = FriendlyByteBuf::readByteArray_2(buf, 262144i32);
        let payload: KisekiSyncPayload = KisekiSyncPayload::new(bytes);
        payload.cast::<JvmObject>()
    }

    pub fn encode(&self, raw_buf: JvmObject, raw_val: JvmObject) {
        let buf: FriendlyByteBuf = raw_buf.cast::<FriendlyByteBuf>();
        let payload: KisekiSyncPayload = raw_val.cast::<KisekiSyncPayload>();
        let _ignored: FriendlyByteBuf = FriendlyByteBuf::writeByteArray(buf, payload.data);
    }
}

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
        let registrar: PayloadRegistrar = RegisterPayloadHandlersEvent::registrar(event, "1");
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
