//! MC 26.4 RenderPearl hardware-instanced client renderer hooked into
//! `RenderLevelStageEvent$AfterTranslucentParticles`.
//!
//! All Minecraft / RenderPearl / Blaze3D / JOML calls are compiled directly to JVM bytecode
//! using `mc-26-4-neoforge-sys` (`mocha bindgen`) with compile-time signature verification.
//! Native Rust handles only pure CPU frame packing and `DirectByteBuffer` `memcpy`.

use std::sync::{Mutex, OnceLock};

use crate::common::commands::TypedHandleExt;
use kiseki_mc_api::Vec3;
use kiseki_mc_api::billboard::camera_from_basis;
use kiseki_mc_api::events::JArrayList;
use kiseki_mc_api::mesh3d::{FramePackerScratch, mesh_library_epoch, with_mesh_library};
use mc_26_4_sys::com::mojang::blaze3d::pipeline::{
    RenderPipeline, RenderPipeline_Builder, RenderPipeline_Snippet,
};
use mc_26_4_sys::com::mojang::blaze3d::systems::RenderSystem;
use mc_26_4_sys::com::mojang::blaze3d::vertex::{
    DefaultVertexFormat, VertexFormat, VertexFormat_Builder,
};
use mc_26_4_sys::com::mojang::renderpearl::api::GpuFormat;
use mc_26_4_sys::com::mojang::renderpearl::api::buffers::{
    GpuBuffer, GpuBufferSlice, GpuBufferSlice_MappedView, TransientMemory,
};
use mc_26_4_sys::com::mojang::renderpearl::api::commands::{CommandEncoder, RenderPass};
use mc_26_4_sys::com::mojang::renderpearl::api::device::GpuDevice;
use mc_26_4_sys::com::mojang::renderpearl::api::pipeline::{
    BindGroupLayout, BindGroupLayout_Builder, BlendFunction, ColorTargetState, CompareOp,
    CompiledRenderPipeline, DepthStencilState, IndexType, PrimitiveTopology,
    RenderPassLayout_Subpass, UniformType,
};
use mc_26_4_sys::com::mojang::renderpearl::api::textures::{GpuSampler, GpuTextureView};
use mc_26_4_sys::java::nio::ByteBuffer as JvmByteBuffer;
use mc_26_4_sys::java::util::function::Supplier;
use mc_26_4_sys::net::minecraft::client::Minecraft;
use mc_26_4_sys::net::minecraft::client::renderer::DynamicGpuData;
use mc_26_4_sys::net::minecraft::client::renderer::pipeline::RenderPipelines;
use mc_26_4_sys::net::minecraft::client::renderer::state::level::{
    CameraRenderState, LevelRenderState,
};
use mc_26_4_sys::net::minecraft::client::renderer::texture::TextureManager;
use mc_26_4_sys::net::minecraft::resources::Identifier;
use mc_26_4_sys::net::minecraft::world::phys::Vec3 as McVec3;
use mc_26_4_sys::org::joml::{Matrix4f, Quaternionf};
use mocha_jvm::jni::objects::{JByteBuffer, JObject, JValue};
use mocha_jvm::{
    Array, JvmObject, JvmStatic, NativeContext, clear_pending_exception_for_fallback, mocha_bind,
    mocha_class, mocha_class_impl, mocha_native,
};

#[mocha_bind(interface = "net/minecraft/client/renderer/texture/TextureHandle")]
pub trait JTextureHandle {
    #[rename("textureView")]
    fn texture_view(&self) -> GpuTextureView;
    fn sampler(&self) -> GpuSampler;
}

#[mocha_bind("net/minecraft/client/renderer/texture/TextureManager")]
pub trait JTextureManager {
    #[rename("getTexture")]
    fn get_texture(&self, id: Identifier) -> JTextureHandle;
}

struct WorldClockState {
    last_instant: std::time::Instant,
    last_mc_time: f64,
    last_mc_change: std::time::Instant,
}

static WORLD_CLOCK: Mutex<Option<WorldClockState>> = Mutex::new(None);
static FRAME_SCRATCH: OnceLock<Mutex<FramePackerScratch>> = OnceLock::new();

/// Computes high-precision elapsed frame time using `Instant::now()` (sub-microsecond precision,
/// avoiding Minecraft `DeltaTracker`'s 1ms integer quantization and 20 Hz partial-tick wrap
/// freezes), while automatically freezing (`0.0`) when single-player is paused (ESC) or under
/// `/tick freeze`.
fn take_world_dt_secs(game_time: i64, world_partial_ticks: f32) -> f64 {
    let now = std::time::Instant::now();
    let curr_mc = kiseki_mc_api::mc_tick_to_sim_time(game_time, world_partial_ticks);
    let Ok(mut guard) = WORLD_CLOCK.lock() else {
        return 0.0;
    };
    match guard.as_mut() {
        Some(st) => {
            let wall_dt = now.duration_since(st.last_instant).as_secs_f64();
            st.last_instant = now;
            if (curr_mc - st.last_mc_time).abs() > 1e-6 {
                st.last_mc_time = curr_mc;
                st.last_mc_change = now;
            }
            // If Minecraft's world clock has not moved for > 80ms, the game is paused (ESC / `/tick freeze`).
            if now.duration_since(st.last_mc_change).as_secs_f64() > 0.08 {
                0.0
            } else if wall_dt.is_finite() && wall_dt > 0.0 {
                wall_dt.min(0.1)
            } else {
                0.0
            }
        }
        None => {
            *guard = Some(WorldClockState {
                last_instant: now,
                last_mc_time: curr_mc,
                last_mc_change: now,
            });
            0.0
        }
    }
}

// ---------------------------------------------------------------------------
// Thin native Rust helpers (pure CPU packing + DirectByteBuffer memcpy only)
// ---------------------------------------------------------------------------

fn alloc_direct_buffer_with_bytes(ctx: &mut NativeContext, bytes: &[u8]) -> JvmObject {
    let Ok(mut env) = ctx.env() else {
        return JvmObject::null();
    };
    let Ok(bb_val) = env.call_static_method(
        "java/nio/ByteBuffer",
        "allocateDirect",
        "(I)Ljava/nio/ByteBuffer;",
        &[JValue::Int(bytes.len() as i32)],
    ) else {
        clear_pending_exception_for_fallback(&mut env);
        return JvmObject::null();
    };
    let Ok(bb) = bb_val.l() else {
        return JvmObject::null();
    };
    let jbb = JByteBuffer::from(bb);
    if let Ok(ptr) = env.get_direct_buffer_address(&jbb)
        && !ptr.is_null()
    {
        // SAFETY: `jbb` was freshly allocated with `bytes.len()` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        }
    }
    unsafe { JvmObject::from_raw(JObject::from(jbb).into_raw()) }
}

fn copy_bytes_into_direct_buffer(ctx: &mut NativeContext, dst_buf: JvmObject, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let Ok(env) = ctx.env() else {
        return;
    };
    let jbb = unsafe { JByteBuffer::from_raw(dst_buf.raw()) };
    if let (Ok(ptr), Ok(cap)) = (
        env.get_direct_buffer_address(&jbb),
        env.get_direct_buffer_capacity(&jbb),
    ) && !ptr.is_null()
        && cap >= bytes.len()
    {
        // SAFETY: `dst_buf` is a live GPU-mapped DirectByteBuffer of capacity `cap >= bytes.len()`.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        }
    }
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_reset_world_clock() {
    if let Ok(mut guard) = WORLD_CLOCK.lock() {
        *guard = None;
    }
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_mesh_library_epoch() -> i64 {
    mesh_library_epoch() as i64
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_static_vbo_buffer(ctx: &mut NativeContext) -> JvmByteBuffer {
    let bytes = with_mesh_library(|lib| lib.vertex_bytes.clone()).unwrap_or_default();
    JvmByteBuffer(alloc_direct_buffer_with_bytes(ctx, &bytes))
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_static_ibo_buffer(ctx: &mut NativeContext) -> JvmByteBuffer {
    let bytes = with_mesh_library(|lib| lib.index_bytes.clone()).unwrap_or_default();
    JvmByteBuffer(alloc_direct_buffer_with_bytes(ctx, &bytes))
}

/// Evaluates all visible Tier-B GPU & Tier-A dynamic casts into L1 scratch and returns
/// the byte length of the packed `48 B/instance` buffer (`0` if no 3D instances visible).
#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
#[allow(clippy::too_many_arguments)]
pub fn native_pack_frame(
    cam_x: f64,
    cam_y: f64,
    cam_z: f64,
    qx: f32,
    qy: f32,
    qz: f32,
    qw: f32,
    depth_far: f32,
    game_time: i64,
    world_partial_ticks: f32,
) -> i32 {
    let frame_dt = take_world_dt_secs(game_time, world_partial_ticks);
    let has_casts =
        kiseki_mc_api::with_client_scheduler(|c| c.subscribed_cast_count() > 0).unwrap_or(false);
    if !has_casts {
        return 0;
    }

    let (right, up, forward) = quat_basis(f64::from(qx), f64::from(qy), f64::from(qz), f64::from(qw));
    let camera = camera_from_basis(
        Vec3::new(cam_x, cam_y, cam_z),
        forward,
        right,
        up,
        f64::from(depth_far),
    );

    let scratch_lock = FRAME_SCRATCH.get_or_init(|| Mutex::new(FramePackerScratch::default()));
    let Ok(mut scratch) = scratch_lock.lock() else {
        return 0;
    };
    kiseki_mc_api::with_client_scheduler_mut(|client| {
        let sim_time = client.advance_frame(frame_dt);
        scratch.pack_visible_frame(client, &camera, sim_time);
    });
    scratch.frame.instance_bytes.len() as i32
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_copy_instances(ctx: &mut NativeContext, dst: JvmByteBuffer) {
    let Some(lock) = FRAME_SCRATCH.get() else {
        return;
    };
    let Ok(scratch) = lock.lock() else {
        return;
    };
    copy_bytes_into_direct_buffer(ctx, dst.0, &scratch.frame.instance_bytes);
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_bucket_count() -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .map(|s| s.frame.buckets.len() as i32)
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_bucket_index_count(idx: i32) -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .and_then(|s| s.frame.buckets.get(idx as usize).map(|b| b.index_count as i32))
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_bucket_instance_count(idx: i32) -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .and_then(|s| {
            s.frame
                .buckets
                .get(idx as usize)
                .map(|b| b.instance_count as i32)
        })
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_bucket_first_index(idx: i32) -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .and_then(|s| s.frame.buckets.get(idx as usize).map(|b| b.first_index as i32))
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_bucket_first_instance(idx: i32) -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .and_then(|s| {
            s.frame
                .buckets
                .get(idx as usize)
                .map(|b| b.first_instance as i32)
        })
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_custom_pipeline_path(pass_id: i32) -> String {
    format!("pipeline/custom_shader_{pass_id}")
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_custom_bucket_count() -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .map(|s| s.frame.custom_buckets.len() as i32)
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_custom_bucket_index_count(idx: i32) -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .and_then(|s| s.frame.custom_buckets.get(idx as usize).map(|b| b.index_count as i32))
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_custom_bucket_instance_count(idx: i32) -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .and_then(|s| s.frame.custom_buckets.get(idx as usize).map(|b| b.instance_count as i32))
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_custom_bucket_first_index(idx: i32) -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .and_then(|s| s.frame.custom_buckets.get(idx as usize).map(|b| b.first_index as i32))
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_custom_bucket_first_instance(idx: i32) -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .and_then(|s| s.frame.custom_buckets.get(idx as usize).map(|b| b.first_instance as i32))
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_custom_bucket_pass_id(idx: i32) -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .and_then(|s| s.frame.custom_buckets.get(idx as usize).map(|b| b.pass_id))
        .unwrap_or(-1)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_billboard_bytes_len() -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .map(|s| s.frame.billboard_bytes.len() as i32)
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_billboard_vertex_count() -> i32 {
    FRAME_SCRATCH
        .get()
        .and_then(|l| l.lock().ok())
        .map(|s| s.frame.billboard_vertices as i32)
        .unwrap_or(0)
}

#[mocha_native(class = "dev/kiseki/mc/neoforge/KisekiRenderNative")]
pub fn native_copy_billboards(ctx: &mut NativeContext, dst: JvmByteBuffer) {
    let Some(lock) = FRAME_SCRATCH.get() else {
        return;
    };
    let Ok(scratch) = lock.lock() else {
        return;
    };
    copy_bytes_into_direct_buffer(ctx, dst.0, &scratch.frame.billboard_bytes);
}

// ---------------------------------------------------------------------------
// Pure JVM bytecode RenderPearl bridge (100% compile-time type-checked!)
// ---------------------------------------------------------------------------

/// Registered custom textured (`Sampler0`) or custom GLSL shader pass entry.
#[mocha_class("dev/kiseki/mc/neoforge/KisekiCustomShaderEntry")]
pub struct KisekiCustomShaderEntry {
    pub vsh: Identifier,
    pub fsh: Identifier,
    pub texture: Identifier,
    pub has_texture: bool,
    pub additive: bool,
    pub pipeline: RenderPipeline,
    pub built: bool,
    pub prewarmed: bool,
}

#[mocha_class_impl]
impl KisekiCustomShaderEntry {
    pub fn new(
        vsh: Identifier,
        fsh: Identifier,
        texture: Identifier,
        has_texture: bool,
        additive: bool,
    ) -> Self {
        Self {
            vsh,
            fsh,
            texture,
            has_texture,
            additive,
            pipeline: JvmObject::null().cast::<RenderPipeline>(),
            built: false,
            prewarmed: !has_texture,
        }
    }
}

#[mocha_class("dev/kiseki/mc/neoforge/KisekiRenderBridge")]
pub struct KisekiRenderBridge;

#[mocha_class_impl]
impl KisekiRenderBridge {
    pub const INITIALIZED: JvmStatic<bool> = JvmStatic::new();
    pub const PIPELINES_WARMED: JvmStatic<bool> = JvmStatic::new();
    pub const MESH_CORE: JvmStatic<RenderPipeline> = JvmStatic::new();
    pub const MESH_SHELL: JvmStatic<RenderPipeline> = JvmStatic::new();
    pub const MESH_BLOOM: JvmStatic<RenderPipeline> = JvmStatic::new();
    pub const BILLBOARD: JvmStatic<RenderPipeline> = JvmStatic::new();
    pub const MESH_VFMT: JvmStatic<VertexFormat> = JvmStatic::new();
    pub const INST_VFMT: JvmStatic<VertexFormat> = JvmStatic::new();
    pub const SAMPLER0_LAYOUT: JvmStatic<BindGroupLayout> = JvmStatic::new();
    pub const CUSTOM_SHADERS: JvmStatic<JArrayList> = JvmStatic::new();
    pub const CUSTOM_INIT: JvmStatic<bool> = JvmStatic::new();
    pub const STATIC_VBO: JvmStatic<GpuBuffer> = JvmStatic::new();
    pub const STATIC_VBO_SLICE: JvmStatic<GpuBufferSlice> = JvmStatic::new();
    pub const STATIC_IBO: JvmStatic<GpuBuffer> = JvmStatic::new();
    pub const UPLOADED_MESH_EPOCH: JvmStatic<i64> = JvmStatic::new();

    /// Clears all custom textured/shader passes prior to a client resource-pack reload.
    pub fn clear_custom_passes() {
        let fresh: JArrayList = JArrayList::new();
        Self::CUSTOM_SHADERS.set(fresh);
        Self::CUSTOM_INIT.set(true);
        kiseki_mc_api::native_clear_mesh_custom_passes();
    }

    /// Pre-warms all custom `Sampler0` textures on the client Render thread **outside** any open
    /// RenderPearl `RenderPass` so `TextureManager.getTexture()` never calls `writeToTexture`
    /// mid-pass.
    pub fn prewarm_custom_textures() {
        if !Self::CUSTOM_INIT.get() {
            return;
        }
        let list: JArrayList = Self::CUSTOM_SHADERS.get();
        let count: i32 = JArrayList::size(list);
        if count <= 0i32 {
            return;
        }
        let mc: Minecraft = Minecraft::getInstance();
        let tm: TextureManager = Minecraft::getTextureManager(mc);
        let jtm: JTextureManager = tm.cast::<JTextureManager>();
        let mut i: i32 = 0i32;
        while i < count {
            let entry: KisekiCustomShaderEntry =
                JArrayList::get(list, i).cast::<KisekiCustomShaderEntry>();
            if entry.has_texture && !entry.prewarmed {
                let _handle: JTextureHandle = JTextureManager::get_texture(jtm, entry.texture);
                entry.prewarmed = true;
            }
            i = i + 1i32;
        }
    }

    /// Registers a custom textured/shader pass for `asset_id` and binds it in `mesh3d`.
    pub fn register_custom_pass(
        asset_id: i32,
        vsh: Identifier,
        fsh: Identifier,
        texture: Identifier,
        has_texture: bool,
        additive: bool,
    ) -> i32 {
        if !Self::CUSTOM_INIT.get() {
            let fresh: JArrayList = JArrayList::new();
            Self::CUSTOM_SHADERS.set(fresh);
            Self::CUSTOM_INIT.set(true);
        }
        let list: JArrayList = Self::CUSTOM_SHADERS.get();
        let pass_id: i32 = JArrayList::size(list);
        let entry: KisekiCustomShaderEntry =
            KisekiCustomShaderEntry::new(vsh, fsh, texture, has_texture, additive);
        let _a: bool = JArrayList::add(list, entry.cast::<JvmObject>());
        kiseki_mc_api::native_set_mesh_custom_pass(asset_id, pass_id);
        pass_id
    }

    fn build_custom_pipeline(entry: KisekiCustomShaderEntry, pass_id: i32) -> RenderPipeline {
        let snippet: RenderPipeline_Snippet = RenderPipelines::MATRICES_FOG_SNIPPET();
        let snippets: Array<RenderPipeline_Snippet> = Array::<RenderPipeline_Snippet>::new(1i32);
        snippets[0i32] = snippet;
        let b: RenderPipeline_Builder = RenderPipeline::builder(snippets);
        let loc_path: String = crate::common::renderer::native_custom_pipeline_path(pass_id);
        let _b0: RenderPipeline_Builder = RenderPipeline_Builder::withLocation_1(
            b,
            Identifier::fromNamespaceAndPath("kiseki", loc_path),
        );
        let _b1: RenderPipeline_Builder = RenderPipeline_Builder::withVertexShader_1(b, entry.vsh);
        let _b2: RenderPipeline_Builder = RenderPipeline_Builder::withFragmentShader_1(b, entry.fsh);
        let _b3: RenderPipeline_Builder =
            RenderPipeline_Builder::withVertexBinding(b, 0i32, Self::MESH_VFMT.get());
        let _b4: RenderPipeline_Builder =
            RenderPipeline_Builder::withVertexBinding(b, 1i32, Self::INST_VFMT.get());
        let _b5: RenderPipeline_Builder =
            RenderPipeline_Builder::withPrimitiveTopology(b, PrimitiveTopology::TRIANGLES());
        let _b6: RenderPipeline_Builder = RenderPipeline_Builder::withCull(b, false);
        let mut blend: BlendFunction = BlendFunction::TRANSLUCENT_PREMULTIPLIED_ALPHA();
        if entry.additive {
            blend = BlendFunction::ADDITIVE();
        }
        let ct: ColorTargetState = ColorTargetState::new(blend);
        let _b7: RenderPipeline_Builder = RenderPipeline_Builder::withColorTargetState_1(b, ct);
        let ds: DepthStencilState =
            DepthStencilState::new_1(CompareOp::GREATER_THAN_OR_EQUAL(), !entry.additive);
        let _b8: RenderPipeline_Builder = RenderPipeline_Builder::withDepthStencilState(b, ds);
        if entry.has_texture {
            let _b9: RenderPipeline_Builder =
                RenderPipeline_Builder::withBindGroupLayout(b, Self::SAMPLER0_LAYOUT.get());
        }
        RenderPipeline_Builder::build(b)
    }

    fn build_instanced_pipeline(
        loc_path: String,
        vsh_path: String,
        fsh_path: String,
        mesh_vfmt: VertexFormat,
        inst_vfmt: VertexFormat,
        blend: BlendFunction,
        depth_write: bool,
    ) -> RenderPipeline {
        let snippet: RenderPipeline_Snippet = RenderPipelines::MATRICES_FOG_SNIPPET();
        let snippets: Array<RenderPipeline_Snippet> = Array::<RenderPipeline_Snippet>::new(1i32);
        snippets[0i32] = snippet;
        let b: RenderPipeline_Builder = RenderPipeline::builder(snippets);
        let _b0: RenderPipeline_Builder =
            RenderPipeline_Builder::withLocation_1(b, Identifier::fromNamespaceAndPath("kiseki", loc_path));
        let _b1: RenderPipeline_Builder = RenderPipeline_Builder::withVertexShader_1(
            b,
            Identifier::fromNamespaceAndPath("kiseki", vsh_path),
        );
        let _b2: RenderPipeline_Builder = RenderPipeline_Builder::withFragmentShader_1(
            b,
            Identifier::fromNamespaceAndPath("kiseki", fsh_path),
        );
        let _b3: RenderPipeline_Builder = RenderPipeline_Builder::withVertexBinding(b, 0i32, mesh_vfmt);
        let _b4: RenderPipeline_Builder = RenderPipeline_Builder::withVertexBinding(b, 1i32, inst_vfmt);
        let _b5: RenderPipeline_Builder =
            RenderPipeline_Builder::withPrimitiveTopology(b, PrimitiveTopology::TRIANGLES());
        let _b6: RenderPipeline_Builder = RenderPipeline_Builder::withCull(b, false);
        let ct: ColorTargetState = ColorTargetState::new(blend);
        let _b7: RenderPipeline_Builder = RenderPipeline_Builder::withColorTargetState_1(b, ct);
        let ds: DepthStencilState =
            DepthStencilState::new_1(CompareOp::GREATER_THAN_OR_EQUAL(), depth_write);
        let _b8: RenderPipeline_Builder = RenderPipeline_Builder::withDepthStencilState(b, ds);
        let pipe: RenderPipeline = RenderPipeline_Builder::build(b);
        pipe
    }

    fn build_billboard_pipeline() -> RenderPipeline {
        let snippet: RenderPipeline_Snippet = RenderPipelines::MATRICES_FOG_SNIPPET();
        let snippets: Array<RenderPipeline_Snippet> = Array::<RenderPipeline_Snippet>::new(1i32);
        snippets[0i32] = snippet;
        let b: RenderPipeline_Builder = RenderPipeline::builder(snippets);
        let _b0: RenderPipeline_Builder = RenderPipeline_Builder::withLocation_1(
            b,
            Identifier::fromNamespaceAndPath("kiseki", "pipeline/kiseki_billboard"),
        );
        let _b1: RenderPipeline_Builder = RenderPipeline_Builder::withVertexShader_1(
            b,
            Identifier::fromNamespaceAndPath("kiseki", "core/kiseki_billboard"),
        );
        let _b2: RenderPipeline_Builder = RenderPipeline_Builder::withFragmentShader_1(
            b,
            Identifier::fromNamespaceAndPath("kiseki", "core/kiseki_billboard"),
        );
        let _b3: RenderPipeline_Builder =
            RenderPipeline_Builder::withVertexBinding(b, 0i32, DefaultVertexFormat::PARTICLE());
        let _b4: RenderPipeline_Builder =
            RenderPipeline_Builder::withPrimitiveTopology(b, PrimitiveTopology::TRIANGLES());
        let _b5: RenderPipeline_Builder = RenderPipeline_Builder::withCull(b, false);
        let ct: ColorTargetState =
            ColorTargetState::new(BlendFunction::TRANSLUCENT_PREMULTIPLIED_ALPHA());
        let _b6: RenderPipeline_Builder = RenderPipeline_Builder::withColorTargetState_1(b, ct);
        let ds: DepthStencilState =
            DepthStencilState::new_1(CompareOp::GREATER_THAN_OR_EQUAL(), false);
        let _b7: RenderPipeline_Builder = RenderPipeline_Builder::withDepthStencilState(b, ds);
        let pipe: RenderPipeline = RenderPipeline_Builder::build(b);
        pipe
    }

    fn upload_static_meshes(device: GpuDevice, epoch: i64) {
        let null_sup: Supplier = JvmObject::null().cast::<Supplier>();
        let vbo_data: JvmByteBuffer = crate::common::renderer::native_static_vbo_buffer();
        let ibo_data: JvmByteBuffer = crate::common::renderer::native_static_ibo_buffer();
        let vbo: GpuBuffer =
            GpuDevice::createBuffer_1(device, null_sup, GpuBuffer::USAGE_VERTEX(), vbo_data);
        let vbo_slice: GpuBufferSlice = GpuBuffer::slice_1(vbo);
        let ibo: GpuBuffer =
            GpuDevice::createBuffer_1(device, null_sup, GpuBuffer::USAGE_INDEX(), ibo_data);
        Self::STATIC_VBO.set(vbo);
        Self::STATIC_VBO_SLICE.set(vbo_slice);
        Self::STATIC_IBO.set(ibo);
        Self::UPLOADED_MESH_EPOCH.set(epoch);
    }

    fn ensure_initialized(device: GpuDevice) {
        let cur_epoch: i64 = crate::common::renderer::native_mesh_library_epoch();
        if Self::INITIALIZED.get() {
            if Self::UPLOADED_MESH_EPOCH.get() != cur_epoch {
                Self::upload_static_meshes(device, cur_epoch);
            }
            return;
        }
        let mesh_fb: VertexFormat_Builder = VertexFormat::builder(0i32);
        let _m0: VertexFormat_Builder =
            VertexFormat_Builder::addAttribute(mesh_fb, "LocalPos", GpuFormat::RGB32_FLOAT());
        let _m1: VertexFormat_Builder =
            VertexFormat_Builder::addAttribute(mesh_fb, "LocalNormal", GpuFormat::RGB32_FLOAT());
        let _m2: VertexFormat_Builder =
            VertexFormat_Builder::addAttribute(mesh_fb, "UV0", GpuFormat::RG32_FLOAT());
        let mesh_vfmt: VertexFormat = VertexFormat_Builder::build(mesh_fb);

        let inst_fb: VertexFormat_Builder = VertexFormat::builder(1i32);
        let _i0: VertexFormat_Builder =
            VertexFormat_Builder::addAttribute(inst_fb, "InstPosScale", GpuFormat::RGBA32_FLOAT());
        let _i1: VertexFormat_Builder =
            VertexFormat_Builder::addAttribute(inst_fb, "InstDirSpin", GpuFormat::RGBA32_FLOAT());
        let _i2: VertexFormat_Builder =
            VertexFormat_Builder::addAttribute(inst_fb, "InstColor", GpuFormat::RGBA8_UNORM());
        let _i3: VertexFormat_Builder =
            VertexFormat_Builder::addAttribute(inst_fb, "InstMeta", GpuFormat::RGB32_FLOAT());
        let inst_vfmt: VertexFormat = VertexFormat_Builder::build(inst_fb);

        let core_p: RenderPipeline = Self::build_instanced_pipeline(
            "pipeline/kiseki_mesh_core",
            "core/kiseki_mesh_core",
            "core/kiseki_mesh_core",
            mesh_vfmt,
            inst_vfmt,
            BlendFunction::TRANSLUCENT_PREMULTIPLIED_ALPHA(),
            true,
        );
        let shell_p: RenderPipeline = Self::build_instanced_pipeline(
            "pipeline/kiseki_mesh_shell",
            "core/kiseki_mesh_shell",
            "core/kiseki_mesh_shell",
            mesh_vfmt,
            inst_vfmt,
            BlendFunction::TRANSLUCENT_PREMULTIPLIED_ALPHA(),
            false,
        );
        let bloom_p: RenderPipeline = Self::build_instanced_pipeline(
            "pipeline/kiseki_mesh_bloom",
            "core/kiseki_mesh_bloom",
            "core/kiseki_mesh_bloom",
            mesh_vfmt,
            inst_vfmt,
            BlendFunction::ADDITIVE(),
            false,
        );
        let bb_p: RenderPipeline = Self::build_billboard_pipeline();
        let bgl_b: BindGroupLayout_Builder = BindGroupLayout::builder();
        let _bgl0: BindGroupLayout_Builder = BindGroupLayout_Builder::withUniform(
            bgl_b,
            "Sampler0",
            UniformType::COMBINED_IMAGE_SAMPLER(),
        );
        let sampler0_layout: BindGroupLayout = BindGroupLayout_Builder::build(bgl_b);

        Self::MESH_VFMT.set(mesh_vfmt);
        Self::INST_VFMT.set(inst_vfmt);
        Self::SAMPLER0_LAYOUT.set(sampler0_layout);
        Self::MESH_CORE.set(core_p);
        Self::MESH_SHELL.set(shell_p);
        Self::MESH_BLOOM.set(bloom_p);
        Self::BILLBOARD.set(bb_p);
        Self::upload_static_meshes(device, cur_epoch);
        Self::INITIALIZED.set(true);
    }

    fn submit_instanced_pass(
        pass: RenderPass,
        subpass: RenderPassLayout_Subpass,
        pipeline: RenderPipeline,
        transform_slice: GpuBufferSlice,
        inst_slice: GpuBufferSlice,
        bucket_count: i32,
    ) {
        let compiled: CompiledRenderPipeline = RenderSystem::getCompiledPipeline(pipeline, subpass);
        RenderPass::setPipeline(pass, compiled);
        RenderSystem::bindDefaultUniforms(pass);
        RenderPass::setUniform_3(pass, "DynamicTransforms", transform_slice);
        RenderPass::setVertexBuffer(pass, 0i32, Self::STATIC_VBO_SLICE.get());
        RenderPass::setVertexBuffer(pass, 1i32, inst_slice);
        RenderPass::setIndexBuffer(pass, Self::STATIC_IBO.get(), IndexType::INT());

        let mut i: i32 = 0i32;
        while i < bucket_count {
            let idx_cnt: i32 = crate::common::renderer::native_bucket_index_count(i);
            let inst_cnt: i32 = crate::common::renderer::native_bucket_instance_count(i);
            let first_idx: i32 = crate::common::renderer::native_bucket_first_index(i);
            let first_inst: i32 = crate::common::renderer::native_bucket_first_instance(i);
            RenderPass::drawIndexed(pass, idx_cnt, inst_cnt, first_idx, 0i32, first_inst);
            i = i + 1i32;
        }
    }

    /// Pre-compiles built-in GLSL pipelines and uploads static 3D meshes once on the first world
    /// render frame so the player's first spell cast never hitches on GPU shader compilation.
    pub fn warmup_in_pass(pass: RenderPass) {
        if Self::PIPELINES_WARMED.get() {
            return;
        }
        let device: GpuDevice = RenderSystem::getDevice();
        Self::ensure_initialized(device);
        let subpass: RenderPassLayout_Subpass = RenderPass::activeSubpass(pass);
        let _c0: CompiledRenderPipeline =
            RenderSystem::getCompiledPipeline(Self::MESH_CORE.get(), subpass);
        let _c1: CompiledRenderPipeline =
            RenderSystem::getCompiledPipeline(Self::MESH_SHELL.get(), subpass);
        let _c2: CompiledRenderPipeline =
            RenderSystem::getCompiledPipeline(Self::MESH_BLOOM.get(), subpass);
        let _c3: CompiledRenderPipeline =
            RenderSystem::getCompiledPipeline(Self::BILLBOARD.get(), subpass);
        Self::PIPELINES_WARMED.set(true);
    }

    pub fn render_into_pass(
        level_state: LevelRenderState,
        pass: RenderPass,
        mv_mat: Matrix4f,
    ) {
        let cam: CameraRenderState = LevelRenderState::cameraRenderState(level_state);
        let pos: McVec3 = CameraRenderState::pos(cam);
        let orient: Quaternionf = CameraRenderState::orientation(cam);
        let depth_far: f32 = CameraRenderState::depthFar(cam);
        let game_time: i64 = LevelRenderState::gameTime(level_state);
        let world_partial_ticks: f32 = LevelRenderState::worldPartialTicks(level_state);

        let inst_bytes: i32 = crate::common::renderer::native_pack_frame(
            McVec3::x(pos),
            McVec3::y(pos),
            McVec3::z(pos),
            Quaternionf::x(orient),
            Quaternionf::y(orient),
            Quaternionf::z(orient),
            Quaternionf::w(orient),
            depth_far,
            game_time,
            world_partial_ticks,
        );
        let bb_bytes: i32 = crate::common::renderer::native_billboard_bytes_len();
        if inst_bytes <= 0i32 && bb_bytes <= 0i32 {
            return;
        }

        let device: GpuDevice = RenderSystem::getDevice();
        Self::ensure_initialized(device);

        let encoder: CommandEncoder = GpuDevice::createCommandEncoder(device);
        let transient: TransientMemory = CommandEncoder::transientMemory(encoder);
        let subpass: RenderPassLayout_Subpass = RenderPass::activeSubpass(pass);

        let dyn_u: DynamicGpuData = RenderSystem::getDynamicUniforms();
        let transform_slice: GpuBufferSlice = DynamicGpuData::writeTransform(dyn_u, mv_mat);

        if inst_bytes > 0i32 {
            let view: GpuBufferSlice_MappedView = TransientMemory::allocateGpuMapped(
                transient,
                inst_bytes as i64,
                16i64,
                GpuBuffer::USAGE_VERTEX(),
            );
            let data_buf: JvmByteBuffer = GpuBufferSlice_MappedView::data(view);
            crate::common::renderer::native_copy_instances(data_buf);
            let inst_slice: GpuBufferSlice = GpuBufferSlice_MappedView::slice(view);
            GpuBufferSlice_MappedView::close(view);

            let buckets: i32 = crate::common::renderer::native_bucket_count();
            if buckets > 0i32 {
                Self::submit_instanced_pass(
                    pass,
                    subpass,
                    Self::MESH_CORE.get(),
                    transform_slice,
                    inst_slice,
                    buckets,
                );
                Self::submit_instanced_pass(
                    pass,
                    subpass,
                    Self::MESH_SHELL.get(),
                    transform_slice,
                    inst_slice,
                    buckets,
                );
                // Pass 3: Wide soft additive volumetric bloom aura (reuses the same instance buffer!)
                Self::submit_instanced_pass(
                    pass,
                    subpass,
                    Self::MESH_BLOOM.get(),
                    transform_slice,
                    inst_slice,
                    buckets,
                );
            }

            // Custom textured (`Sampler0`) or custom GLSL shader buckets:
            let custom_buckets: i32 = crate::common::renderer::native_custom_bucket_count();
            if custom_buckets > 0i32 && Self::CUSTOM_INIT.get() {
                let list: JArrayList = Self::CUSTOM_SHADERS.get();
                let mc: Minecraft = Minecraft::getInstance();
                let tm: TextureManager = Minecraft::getTextureManager(mc);
                let jtm: JTextureManager = tm.cast::<JTextureManager>();
                let mut ci: i32 = 0i32;
                while ci < custom_buckets {
                    let pass_id: i32 = crate::common::renderer::native_custom_bucket_pass_id(ci);
                    if pass_id >= 0i32 && pass_id < JArrayList::size(list) {
                        let entry: KisekiCustomShaderEntry =
                            JArrayList::get(list, pass_id).cast::<KisekiCustomShaderEntry>();
                        if entry.has_texture && !entry.prewarmed {
                            ci = ci + 1i32;
                            continue;
                        }
                        if !entry.built {
                            entry.pipeline = Self::build_custom_pipeline(entry, pass_id);
                            entry.built = true;
                        }
                        let compiled: CompiledRenderPipeline =
                            RenderSystem::getCompiledPipeline(entry.pipeline, subpass);
                        RenderPass::setPipeline(pass, compiled);
                        RenderSystem::bindDefaultUniforms(pass);
                        RenderPass::setUniform_3(pass, "DynamicTransforms", transform_slice);
                        if entry.has_texture {
                            let handle: JTextureHandle =
                                JTextureManager::get_texture(jtm, entry.texture);
                            let tview: GpuTextureView = JTextureHandle::texture_view(handle);
                            let tsamp: GpuSampler = JTextureHandle::sampler(handle);
                            RenderPass::setUniform_1(pass, "Sampler0", tview, tsamp);
                        }
                        RenderPass::setVertexBuffer(pass, 0i32, Self::STATIC_VBO_SLICE.get());
                        RenderPass::setVertexBuffer(pass, 1i32, inst_slice);
                        RenderPass::setIndexBuffer(pass, Self::STATIC_IBO.get(), IndexType::INT());
                        let idx_cnt: i32 =
                            crate::common::renderer::native_custom_bucket_index_count(ci);
                        let inst_cnt: i32 =
                            crate::common::renderer::native_custom_bucket_instance_count(ci);
                        let first_idx: i32 =
                            crate::common::renderer::native_custom_bucket_first_index(ci);
                        let first_inst: i32 =
                            crate::common::renderer::native_custom_bucket_first_instance(ci);
                        RenderPass::drawIndexed(pass, idx_cnt, inst_cnt, first_idx, 0i32, first_inst);
                    }
                    ci = ci + 1i32;
                }
            }
        }

        if bb_bytes > 0i32 {
            let bb_verts: i32 = crate::common::renderer::native_billboard_vertex_count();
            if bb_verts > 0i32 {
                let view: GpuBufferSlice_MappedView = TransientMemory::allocateGpuMapped(
                    transient,
                    bb_bytes as i64,
                    16i64,
                    GpuBuffer::USAGE_VERTEX(),
                );
                let data_buf: JvmByteBuffer = GpuBufferSlice_MappedView::data(view);
                crate::common::renderer::native_copy_billboards(data_buf);
                let bb_slice: GpuBufferSlice = GpuBufferSlice_MappedView::slice(view);
                GpuBufferSlice_MappedView::close(view);

                let compiled: CompiledRenderPipeline =
                    RenderSystem::getCompiledPipeline(Self::BILLBOARD.get(), subpass);
                RenderPass::setPipeline(pass, compiled);
                RenderSystem::bindDefaultUniforms(pass);
                RenderPass::setUniform_3(pass, "DynamicTransforms", transform_slice);
                RenderPass::setVertexBuffer(pass, 0i32, bb_slice);
                RenderPass::draw(pass, bb_verts, 1i32, 0i32, 0i32);
            }
        }
    }
}

/// Computes camera `(right, up, forward)` unit vectors from a JOML `Quaternionf`.
#[inline]
fn quat_basis(x: f64, y: f64, z: f64, w: f64) -> (Vec3, Vec3, Vec3) {
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;

    let right = Vec3::new(1.0 - 2.0 * (yy + zz), 2.0 * (xy + wz), 2.0 * (xz - wy));
    let up = Vec3::new(2.0 * (xy - wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz + wx));
    let forward = Vec3::new(
        -(2.0 * (xz + wy)),
        -(2.0 * (yz - wx)),
        -(1.0 - 2.0 * (xx + yy)),
    );
    (right, up, forward)
}
