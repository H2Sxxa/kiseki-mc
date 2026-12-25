//! Loader-agnostic `kiseki:sync` `CustomPacketPayload` and `StreamCodec` (pure JVM bytecode).
//!
//! Shared identically by both NeoForge (`loader::neoforge::network`) and Fabric (`loader::fabric`).

use crate::common::commands::TypedHandleExt;
use mc_26_4_neoforge_sys::net::minecraft::network::FriendlyByteBuf;
use mc_26_4_neoforge_sys::net::minecraft::network::codec::StreamCodec;
use mc_26_4_neoforge_sys::net::minecraft::network::protocol::common::custom::{
    CustomPacketPayload, CustomPacketPayload_Type,
};
use mc_26_4_neoforge_sys::net::minecraft::resources::Identifier;
use mocha_jvm::{Array, JvmObject, JvmStatic, mocha_class, mocha_class_impl};

/// `CustomPacketPayload` carrying one binary-encoded `kiseki_mc_core::SyncPacket`.
#[mocha_class("dev/kiseki/mc/common/KisekiSyncPayload", implements = [CustomPacketPayload])]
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
#[mocha_class("dev/kiseki/mc/common/KisekiSyncCodec", implements = [StreamCodec])]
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
