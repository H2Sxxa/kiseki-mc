//! Client-side render scheduler: zero-collision, zero-`SimulationWorld` GPU-driven path
//! (`GpuSegmentBatch::pack_from_kir`), Tier-A CPU fallback, cast-level frustum culling,
//! and render VRAM/instance budgets.

use std::collections::HashMap;

use kiseki_core::{
    AdvancementConfig, AnalyticEnvironmentSnapshot, AnchorId, BindingKind, EntitySnapshot,
    HostBindings, ProgramOrigin, ReplayLog, SimTime, SimulationWorld, UnitId, Vec3, WallBarrier,
};
use kiseki_ir::{Aabb3, TrajectoryPrimitive};
use kiseki_render::{
    CameraSnapshot, ExportBatch, ExportInstanceAbi, GpuSegmentBatch, KisekiEngine, LodThresholds,
    ViewFrustum,
};

use crate::clock::ClientClockSync;
use crate::error::BridgeError;
use crate::protocol::{CastControlOp, CastId, DimensionId, SyncPacket};
use crate::spell::SpellRegistry;

/// Explicit client-side GPU & instance budget preventing VRAM exhaustion and overdraw spikes.
#[derive(Clone, Copy, Debug)]
pub struct ClientRenderBudget {
    /// Maximum total GPU-resident `GpuSegmentAbi` segments allowed across all Tier-B casts.
    pub max_gpu_segments: usize,
    /// Maximum per-cast segments eligible for Tier-B upload.
    pub max_segments_per_cast: usize,
    /// Distance thresholds for Tier-A CPU LOD classification.
    pub lod_thresholds: LodThresholds,
}

impl ClientRenderBudget {
    /// Standard Minecraft client budget (`1_000_000` GPU segments ≈ `176 MiB` VRAM cap).
    pub const fn minecraft_standard() -> Self {
        Self {
            max_gpu_segments: 1_000_000,
            max_segments_per_cast: 1_000_000,
            lod_thresholds: LodThresholds {
                high_max_dist: 32.0,
                medium_max_dist: 96.0,
                low_max_dist: 256.0,
            },
        }
    }
}

/// Render representation chosen for a subscribed client cast.
pub enum ClientCastBackend {
    /// Tier-B GPU-Driven (`GpuSegmentAbi`, `176 B`/segment): zero persistent `SimulationWorld`.
    GpuDriven {
        /// Upload-once immutable segment buffer ready for RenderPearl `writeToBuffer`.
        batch: GpuSegmentBatch,
        /// Whether this buffer still needs initial upload or a sparse `t_end` patch on the GPU.
        gpu_dirty: bool,
    },
    /// Tier-A CPU extraction fallback for casts with dynamic `Anchor`, `color_cycle`, or triggers.
    CpuFallback {
        /// Client-side `SimulationWorld` advancing triggers (`on time`, `aim`, `burst`) locally.
        world: SimulationWorld,
        /// Wall barrier state for trigger evaluation.
        barrier: WallBarrier,
        /// Replay log receiving trigger events.
        replay: ReplayLog,
        /// Highest local cast time already evaluated for triggers.
        evaluated_up_to: SimTime,
        /// `true` if any unit has a client-evaluable trigger (`TimedPatch`, `Homing`, `Proximity`).
        /// Casts with only `WallReflect` skip per-frame client trigger evaluation in `O(1)`.
        has_local_triggers: bool,
    },
}

/// Client-side state for one AOI-subscribed spell cast.
pub struct ClientCast {
    /// Unique cast identifier.
    pub cast_id: CastId,
    /// Dimension owning this cast.
    pub dim_id: DimensionId,
    /// Global simulation timestamp at which local `tau = 0` begins.
    pub t_origin: SimTime,
    /// Local-space conservative bounding box (used to expand `world_bounds` on dynamic anchors).
    pub local_bounds: Option<Aabb3>,
    /// Conservative world-space bounds used for `O(1)` cast-level frustum culling.
    pub world_bounds: Option<Aabb3>,
    /// Selected render backend (`GpuDriven` or `CpuFallback`).
    pub backend: ClientCastBackend,
}

impl ClientCast {
    /// Returns `true` if this cast uses the zero-`SimulationWorld` GPU-driven path.
    pub const fn is_gpu_driven(&self) -> bool {
        matches!(self.backend, ClientCastBackend::GpuDriven { .. })
    }

    /// Returns the number of GPU segments if this cast is [`ClientCastBackend::GpuDriven`].
    pub fn gpu_segment_count(&self) -> usize {
        match &self.backend {
            ClientCastBackend::GpuDriven { batch, .. } => batch.segments.len(),
            ClientCastBackend::CpuFallback { .. } => 0,
        }
    }

    fn apply_control(&mut self, op: &CastControlOp) {
        if let CastControlOp::AnchorUpdate { position, .. } = op {
            crate::server::expand_bounds_for_anchor(
                &mut self.world_bounds,
                self.local_bounds,
                *position,
            );
        }
        match &mut self.backend {
            ClientCastBackend::GpuDriven { batch, gpu_dirty } => match op {
                CastControlOp::CancelCast { t_kill } => {
                    let local_t = (*t_kill - self.t_origin).max(0.0) as f32;
                    for seg in &mut batch.segments {
                        seg.time_meta[1] = seg.time_meta[1].min(local_t);
                    }
                    *gpu_dirty = true;
                }
                CastControlOp::KillUnitsBatch {
                    t_kill,
                    local_unit_ids,
                } => {
                    let local_t = (*t_kill - self.t_origin).max(0.0) as f32;
                    for &raw in local_unit_ids {
                        if let Some(seg) = batch.segments.get_mut(raw as usize) {
                            seg.time_meta[1] = seg.time_meta[1].min(local_t);
                        }
                    }
                    *gpu_dirty = true;
                }
                CastControlOp::ClearVolume { .. }
                | CastControlOp::AnchorUpdate { .. }
                | CastControlOp::UnitTransition { .. }
                | CastControlOp::EntitySnapshotsBatch { .. }
                | CastControlOp::UnitTransitionsBatch { .. } => {}
            },
            ClientCastBackend::CpuFallback { world, .. } => match op {
                CastControlOp::CancelCast { t_kill } => {
                    let local_t = (*t_kill - self.t_origin).max(0.0);
                    for raw in 0..world.units().len() {
                        let _ = world.kill_unit(UnitId(raw as u32), local_t);
                    }
                }
                CastControlOp::KillUnitsBatch {
                    t_kill,
                    local_unit_ids,
                } => {
                    let local_t = (*t_kill - self.t_origin).max(0.0);
                    for &raw in local_unit_ids {
                        let _ = world.kill_unit(UnitId(raw), local_t);
                    }
                }
                CastControlOp::AnchorUpdate {
                    anchor_id,
                    t_sample,
                    position,
                    velocity,
                    orientation,
                } => {
                    let local_t = (*t_sample - self.t_origin).max(0.0);
                    let aid = AnchorId(*anchor_id);
                    if world.ensure_anchor_slot(aid).is_ok() {
                        let traj = TrajectoryPrimitive::Linear {
                            origin: *position,
                            velocity: *velocity,
                        };
                        match orientation {
                            Some([yaw, pitch]) => {
                                let _ = world.update_anchor_pose(
                                    aid,
                                    local_t,
                                    traj,
                                    f64::from(*yaw),
                                    f64::from(*pitch),
                                );
                            }
                            None => {
                                let _ = world.update_anchor(aid, local_t, traj);
                            }
                        }
                    }
                }
                CastControlOp::UnitTransition {
                    unit_id,
                    t_split,
                    trajectory,
                    color_rgba,
                    emissive,
                } => {
                    let local_t = (*t_split - self.t_origin).max(0.0);
                    let uid = UnitId(*unit_id);
                    if let Ok(mut hdr) = world.tail_segment_header(uid) {
                        hdr.appearance.base_color = *color_rgba;
                        hdr.appearance.base_emissive = *emissive;
                        let _ = world.transition_unit(uid, local_t, *trajectory, hdr);
                    }
                }
                CastControlOp::EntitySnapshotsBatch {
                    t_sample,
                    snapshots,
                } => {
                    let local_t = (*t_sample - self.t_origin).max(0.0);
                    for snap in snapshots {
                        let _ = world.record_entity_snapshot(
                            local_t,
                            EntitySnapshot::new(snap.tag.clone(), snap.position, snap.velocity)
                                .with_id_and_bits(snap.id, 0),
                        );
                    }
                }
                CastControlOp::UnitTransitionsBatch { t_base, items } => {
                    for item in items {
                        let local_t =
                            (*t_base + f64::from(item.dt_offset) - self.t_origin).max(0.0);
                        let uid = UnitId(item.unit_id);
                        if let Ok(mut hdr) = world.tail_segment_header(uid) {
                            if let Some(rgba) = item.color_rgba {
                                hdr.appearance.base_color = rgba;
                            }
                            if let Some(em) = item.emissive {
                                hdr.appearance.base_emissive = em;
                            }
                            let _ = world.transition_unit(uid, local_t, item.trajectory, hdr);
                        }
                    }
                }
                CastControlOp::ClearVolume { .. } => {}
            },
        }
    }
}

/// Descriptor for a Tier-B GPU-driven cast visible in the current camera frustum.
#[derive(Clone, Copy, Debug)]
pub struct VisibleGpuCast<'a> {
    /// Cast identifier.
    pub cast_id: CastId,
    /// Local elapsed time `t_now - t_origin` passed in `pushConstants`.
    pub local_time: f32,
    /// Zero-copy `GpuSegmentAbi` byte slice (`176 B` stride).
    pub segment_bytes: &'a [u8],
    /// Number of segments to pass to `RenderPass.drawIndexed` / `draw`.
    pub segment_count: usize,
    /// `true` when the RenderPearl `GpuBuffer` needs initial upload or re-upload.
    pub needs_upload: bool,
}

/// Client-side render scheduler isolated from the server thread.
pub struct ClientScheduler {
    budget: ClientRenderBudget,
    spells: SpellRegistry,
    host_bindings: HostBindings,
    clock: ClientClockSync,
    active_dim: Option<DimensionId>,
    casts: HashMap<CastId, ClientCast>,
    engine: KisekiEngine,
    gpu_segments_used: usize,
}

impl ClientScheduler {
    /// Creates a new client scheduler with `budget`.
    pub fn new(budget: ClientRenderBudget) -> Self {
        Self {
            budget,
            spells: SpellRegistry::new(),
            host_bindings: HostBindings::new(),
            clock: ClientClockSync::minecraft_standard(),
            active_dim: None,
            casts: HashMap::new(),
            engine: KisekiEngine::new(),
            gpu_segments_used: 0,
        }
    }

    /// Sets the symbolic [`HostBindings`] (e.g. Studio asset atlas IDs) used when unpacking `.kir`.
    pub fn set_host_bindings(&mut self, bindings: HostBindings) {
        self.host_bindings = bindings;
    }

    /// Creates a client scheduler with standard Minecraft `1M` GPU budget.
    pub fn minecraft_standard() -> Self {
        Self::new(ClientRenderBudget::minecraft_standard())
    }

    /// Returns mutable access to the client's [`SpellRegistry`].
    pub fn spells_mut(&mut self) -> &mut SpellRegistry {
        &mut self.spells
    }

    /// Advances the client's smooth PLL clock by `dt_secs`.
    pub fn advance_frame(&mut self, dt_secs: f64) -> SimTime {
        self.clock.advance_frame(dt_secs)
    }

    /// Returns the current smoothed continuous client simulation time.
    pub const fn current_time(&self) -> SimTime {
        self.clock.current_time()
    }

    /// Decodes and applies an opaque binary [`SyncPacket`] received from the server.
    pub fn apply_packet_bytes(&mut self, bytes: &[u8]) -> Result<(), BridgeError> {
        let packet = SyncPacket::decode(bytes)?;
        self.apply_packet(packet)
    }

    /// Applies a decoded [`SyncPacket`] received from the server.
    pub fn apply_packet(&mut self, packet: SyncPacket) -> Result<(), BridgeError> {
        match packet {
            SyncPacket::ClockSync {
                dim_id,
                server_time,
                ..
            } => {
                if self.active_dim != Some(dim_id) {
                    self.clear_all_casts();
                    self.active_dim = Some(dim_id);
                }
                self.clock.on_server_sync(server_time);
            }
            SyncPacket::EnterCast {
                cast_id,
                dim_id,
                spell_id,
                t_origin,
                origin,
                yaw_rad,
                pitch_rad,
                history,
                ..
            } => {
                if self.active_dim != Some(dim_id) {
                    self.clear_all_casts();
                    self.active_dim = Some(dim_id);
                }
                if self.casts.contains_key(&cast_id) {
                    return Ok(());
                }

                let asset = self.spells.get(spell_id)?;
                let check = asset.check_bindings(&self.host_bindings);
                if !check.is_ok() {
                    return Err(BridgeError::MissingBindings {
                        spell_id: spell_id.0,
                        summary: check.missing_summary(),
                    });
                }
                let world_bounds =
                    asset.world_bounds_at_pose(origin, f64::from(yaw_rad), f64::from(pitch_rad));
                let remaining_budget = self
                    .budget
                    .max_gpu_segments
                    .saturating_sub(self.gpu_segments_used)
                    .min(self.budget.max_segments_per_cast);

                let kir = asset.resolve_kir_for_cast(cast_id, &self.host_bindings)?;
                let backend = if let Some(batch) = GpuSegmentBatch::pack_from_kir_with_pose(
                    &kir,
                    &self.host_bindings,
                    origin,
                    f64::from(yaw_rad),
                    f64::from(pitch_rad),
                    remaining_budget,
                )? {
                    self.gpu_segments_used = self
                        .gpu_segments_used
                        .saturating_add(batch.segments.len());
                    ClientCastBackend::GpuDriven {
                        batch,
                        gpu_dirty: true,
                    }
                } else {
                    let mut world = SimulationWorld::new();
                    for entry in &asset.manifest.bindings {
                        if entry.kind == BindingKind::Anchor
                            && let Some(val) =
                                self.host_bindings.resolve(BindingKind::Anchor, &entry.symbol)
                        {
                            world.ensure_anchor_slot(AnchorId(val.max(0.0).round() as u32))?;
                        }
                    }
                    world.load_kir_program_with_origin(
                        &kir,
                        &self.host_bindings,
                        ProgramOrigin::FixedPose {
                            origin,
                            yaw_rad: f64::from(yaw_rad),
                            pitch_rad: f64::from(pitch_rad),
                        },
                    )?;
                    let has_local_triggers = (0..world.units().len()).any(|raw| {
                        world
                            .unit_triggers(UnitId(raw as u32))
                            .iter()
                            .any(|r| !matches!(r, kiseki_core::TriggerRule::WallReflect { .. }))
                    });
                    ClientCastBackend::CpuFallback {
                        world,
                        barrier: WallBarrier::new(),
                        replay: ReplayLog::new(),
                        evaluated_up_to: 0.0,
                        has_local_triggers,
                    }
                };

                let mut cast = ClientCast {
                    cast_id,
                    dim_id,
                    t_origin,
                    local_bounds: asset.local_bounds,
                    world_bounds,
                    backend,
                };
                for op in &history {
                    cast.apply_control(op);
                }
                self.casts.insert(cast_id, cast);
            }
            SyncPacket::LeaveCast { cast_id } => {
                if let Some(removed) = self.casts.remove(&cast_id) {
                    self.gpu_segments_used = self
                        .gpu_segments_used
                        .saturating_sub(removed.gpu_segment_count());
                }
            }
            SyncPacket::CastControl { cast_id, op } => {
                if let Some(cast) = self.casts.get_mut(&cast_id) {
                    cast.apply_control(&op);
                }
            }
            SyncPacket::RegisterSpell {
                spell_id,
                kir_bytes,
                dmk_source,
                bindings,
            } => {
                for (kind_tag, symbol, value) in bindings {
                    let kind = match kind_tag {
                        0 => BindingKind::Asset,
                        1 => BindingKind::Material,
                        2 => BindingKind::Parameter,
                        3 => BindingKind::Anchor,
                        _ => continue,
                    };
                    if value.is_finite() {
                        let current = std::mem::take(&mut self.host_bindings);
                        self.host_bindings = current.bind(kind, symbol, value);
                    }
                }
                self.spells
                    .register_kir_with_source(spell_id, kir_bytes, dmk_source.as_deref())?;
            }
        }
        Ok(())
    }

    /// Returns all Tier-B GPU-driven casts that pass `O(1)` cast-level frustum culling.
    pub fn visible_gpu_casts(&self, camera: &CameraSnapshot) -> Vec<VisibleGpuCast<'_>> {
        let frustum = ViewFrustum::from_camera(camera);
        let now = self.clock.current_time();
        let mut out = Vec::new();

        for cast in self.casts.values() {
            let ClientCastBackend::GpuDriven { batch, gpu_dirty } = &cast.backend else {
                continue;
            };
            if batch.segments.is_empty() {
                continue;
            }
            if let Some(bounds) = cast.world_bounds
                && !frustum_intersects_aabb(&frustum, bounds)
            {
                continue;
            }
            out.push(VisibleGpuCast {
                cast_id: cast.cast_id,
                local_time: (now - cast.t_origin).max(0.0) as f32,
                segment_bytes: batch.as_bytes(),
                segment_count: batch.segments.len(),
                needs_upload: *gpu_dirty,
            });
        }
        out
    }

    /// Marks `cast_id`'s Tier-B GPU buffer as uploaded to RenderPearl.
    pub fn mark_gpu_uploaded(&mut self, cast_id: CastId) {
        if let Some(cast) = self.casts.get_mut(&cast_id)
            && let ClientCastBackend::GpuDriven { gpu_dirty, .. } = &mut cast.backend
        {
            *gpu_dirty = false;
        }
    }

    /// Advances all active Tier-A `CpuFallback` casts' declarative triggers (`on time`, `aim`,
    /// `burst`) up to the current smoothed client clock, feeding `entities` snapshots (e.g. `player`).
    pub fn advance_fallback_triggers(&mut self, entities: &[EntitySnapshot]) {
        let now = self.clock.current_time();
        let Ok(cfg) = AdvancementConfig::new(32, 1e-3, 1e-3) else {
            return;
        };
        let mut empty_env = AnalyticEnvironmentSnapshot::new(16, 8);

        for cast in self.casts.values_mut() {
            let ClientCastBackend::CpuFallback {
                world,
                barrier,
                replay,
                evaluated_up_to,
                has_local_triggers,
            } = &mut cast.backend
            else {
                continue;
            };
            if !*has_local_triggers {
                continue;
            }
            let local_t = (now - cast.t_origin).max(0.0);
            if local_t <= *evaluated_up_to + 1e-6 {
                continue;
            }
            for snap in entities {
                let _ = world.record_entity_snapshot(local_t, snap.clone());
            }
            let _ = world.evaluate_triggers_up_to(&mut empty_env, barrier, &cfg, local_t, replay);
            *evaluated_up_to = local_t;
        }
    }

    /// Extracts ALL visible instances across both Tier-B (`GpuDriven`) and Tier-A (`CpuFallback`)
    /// casts at `sim_time` into a single unified [`ExportInstanceAbi`] buffer!
    ///
    /// Host renderers without a Compute Shader only need to consume this one unified slice.
    pub fn extract_all_visible_instances(
        &self,
        camera: &CameraSnapshot,
        sim_time: SimTime,
        max_dist: f32,
        out: &mut Vec<ExportInstanceAbi>,
    ) {
        let frustum = ViewFrustum::from_camera(camera);
        for cast in self.casts.values() {
            if let Some(bounds) = cast.world_bounds
                && !frustum_intersects_aabb(&frustum, bounds)
            {
                continue;
            }
            let local_t = (sim_time - cast.t_origin).max(0.0);
            match &cast.backend {
                ClientCastBackend::GpuDriven { batch, .. } => {
                    if !batch.segments.is_empty() {
                        batch.evaluate_visible_into(camera, local_t as f32, max_dist, out);
                    }
                }
                ClientCastBackend::CpuFallback { world, .. } => {
                    let extracted = if world.units().len() < 2048 {
                        self.engine.extract_export_batch(
                            world,
                            camera,
                            &self.budget.lod_thresholds,
                            local_t,
                        )
                    } else {
                        self.engine.extract_export_batch_parallel(
                            world,
                            camera,
                            &self.budget.lod_thresholds,
                            local_t,
                        )
                    };
                    if let Ok(batch) = extracted {
                        out.extend(batch.instances);
                    }
                }
            }
        }
    }

    /// Extracts all visible Tier-A `CpuFallback` casts at `sim_time` into `out` (`ExportInstanceAbi`).
    pub fn extract_visible_fallback_instances(
        &self,
        camera: &CameraSnapshot,
        sim_time: SimTime,
        out: &mut Vec<ExportInstanceAbi>,
    ) {
        let frustum = ViewFrustum::from_camera(camera);
        for cast in self.casts.values() {
            let ClientCastBackend::CpuFallback { world, .. } = &cast.backend else {
                continue;
            };
            if let Some(bounds) = cast.world_bounds
                && !frustum_intersects_aabb(&frustum, bounds)
            {
                continue;
            }
            let local_t = (sim_time - cast.t_origin).max(0.0);
            if let Ok(batch) = self.engine.extract_export_batch_parallel(
                world,
                camera,
                &self.budget.lod_thresholds,
                local_t,
            ) {
                out.extend(batch.instances);
            }
        }
    }

    /// Extracts all visible Tier-A fallback casts into `out_bytes` (`80 B` `ExportInstanceAbi` stride)
    /// and returns the total number of exported instances.
    pub fn extract_cpu_fallback_bytes_into(
        &self,
        camera: &CameraSnapshot,
        out_bytes: &mut [u8],
    ) -> Result<usize, BridgeError> {
        let frustum = ViewFrustum::from_camera(camera);
        let now = self.clock.current_time();
        let mut merged = ExportBatch::default();

        for cast in self.casts.values() {
            let ClientCastBackend::CpuFallback { world, .. } = &cast.backend else {
                continue;
            };
            if let Some(bounds) = cast.world_bounds
                && !frustum_intersects_aabb(&frustum, bounds)
            {
                continue;
            }
            let local_t = (now - cast.t_origin).max(0.0);
            let batch = self.engine.extract_export_batch_parallel(
                world,
                camera,
                &self.budget.lod_thresholds,
                local_t,
            )?;
            merged.instances.extend(batch.instances);
        }

        let src = merged.as_bytes();
        if src.len() > out_bytes.len() {
            return Err(BridgeError::BufferTooSmall {
                required: src.len(),
                provided: out_bytes.len(),
            });
        }
        out_bytes[..src.len()].copy_from_slice(src);
        Ok(merged.instances.len())
    }

    /// Clears all subscribed casts and resets GPU segment accounting and clock sync.
    pub fn clear_all_casts(&mut self) {
        self.casts.clear();
        self.gpu_segments_used = 0;
        self.clock = ClientClockSync::minecraft_standard();
    }

    /// Returns the number of currently subscribed client casts.
    pub fn subscribed_cast_count(&self) -> usize {
        self.casts.len()
    }

    /// Returns total GPU-resident `GpuSegmentAbi` segments currently allocated.
    pub const fn gpu_segments_used(&self) -> usize {
        self.gpu_segments_used
    }

    /// Looks up a subscribed client cast by `cast_id`.
    pub fn cast(&self, cast_id: CastId) -> Option<&ClientCast> {
        self.casts.get(&cast_id)
    }

    /// Returns the fixed byte stride of one [`ExportInstanceAbi`] record (`80` bytes).
    pub const fn export_instance_stride() -> usize {
        core::mem::size_of::<ExportInstanceAbi>()
    }
}

#[inline]
fn frustum_intersects_aabb(frustum: &ViewFrustum, aabb: Aabb3) -> bool {
    let center = Vec3::new(
        0.5 * (aabb.min().x + aabb.max().x),
        0.5 * (aabb.min().y + aabb.max().y),
        0.5 * (aabb.min().z + aabb.max().z),
    );
    let half = Vec3::new(
        0.5 * (aabb.max().x - aabb.min().x),
        0.5 * (aabb.max().y - aabb.min().y),
        0.5 * (aabb.max().z - aabb.min().z),
    );
    let radius = (half.x * half.x + half.y * half.y + half.z * half.z).sqrt();
    frustum.intersects_sphere(center, radius)
}
