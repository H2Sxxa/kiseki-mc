//! Headless authoritative server scheduler: dual-radius AOI, per-cast lazy `SimulationWorld`,
//! batched voxel terrain snapshots, and player-centric parallel hit detection.

use std::collections::{HashMap, HashSet};

use kiseki_core::{
    AdvancementConfig, AnchorId, BindingKind, EntityContact, EntitySnapshot, EntityVolume,
    EnvironmentField, HostBindings, HostEventKind, ProgramOrigin, ReplayLog, SimTime,
    SimulationWorld, TransitionReason, TriggerRule, UnitEvent, UnitId, Vec3, VoxelDelta,
    VoxelEnvironmentSnapshot, WallBarrier, WallPolicy, query_entity_contacts_direct,
};
use kiseki_ir::{Aabb3, TimeInterval, TrajectoryPrimitive};

use crate::clock::mc_tick_to_sim_time;
use crate::error::BridgeError;
use crate::protocol::{
    CastControlOp, CastId, CompactTransition, DimensionId, PlayerId, SyncPacket, WireEntitySnapshot,
};
use crate::spell::{SpellId, SpellRegistry};

/// Outbound packet routed to a specific player.
#[derive(Clone, Debug, PartialEq)]
pub struct OutboundPacket {
    /// Target player ID.
    pub player_id: PlayerId,
    /// Encodable synchronization packet.
    pub packet: SyncPacket,
}

/// Server-side player tracking snapshot used for AOI subscription updates.
#[derive(Clone, Copy, Debug)]
pub struct PlayerObserver {
    /// Unique player identifier.
    pub player_id: PlayerId,
    /// Current world-space position of the player.
    pub position: Vec3,
    /// Player's client render/view distance in blocks.
    pub view_distance: f64,
}

/// Parameters for casting a registered `.kir` spell on the server.
#[derive(Clone, Copy, Debug)]
pub struct CastSpec {
    /// Target dimension.
    pub dim_id: DimensionId,
    /// Registered `.kir` spell ID.
    pub spell_id: SpellId,
    /// World-space origin of the cast.
    pub origin: Vec3,
    /// Horizontal yaw angle in radians (Kiseki canonical `+X` forward).
    pub yaw_rad: f32,
    /// Vertical elevation pitch angle in radians (`+` pitches upward).
    pub pitch_rad: f32,
    /// Maximum visual tracking distance in blocks (spectators outside `CastBounds` can still see).
    pub visibility_range: f32,
    /// Whether this cast can collide with entities (`false` skips server `SimulationWorld` entirely).
    pub collidable: bool,
    /// Optional MC entity ID of the caster (`-1` if none; excluded from hits when `friendly_fire == false`).
    pub caster_entity_id: i32,
}

/// Explicit configuration for the headless server scheduler.
#[derive(Clone, Copy, Debug)]
pub struct ServerConfig {
    /// Voxel region edge length (`16` matches Minecraft chunk sections).
    pub region_size: i32,
    /// Per-region dirty-rate budget before on-demand terrain fallback.
    pub dirty_rate_budget: u32,
    /// Extra distance added to `R_enter` before unsubscribing a player (`LeaveCast` hysteresis).
    pub aoi_exit_hysteresis: f64,
    /// Conservative Advancement tolerances for terrain & entity sweeps.
    pub advancement: AdvancementConfig,
}

impl ServerConfig {
    /// Standard Minecraft server configuration (`16x16x16` chunk sections, `32`-block hysteresis).
    pub fn minecraft_standard() -> Result<Self, BridgeError> {
        Ok(Self {
            region_size: 16,
            dirty_rate_budget: 8,
            aoi_exit_hysteresis: 32.0,
            advancement: AdvancementConfig::new(32, 1e-3, 1e-3)?,
        })
    }
}

/// Authoritative per-cast hit result tagged with its originating [`CastId`].
#[derive(Clone, Debug, PartialEq)]
pub struct CastEntityHit {
    /// Cast that produced this hit.
    pub cast_id: CastId,
    /// Optional MC entity ID of the caster (`-1` if none).
    pub caster_entity_id: i32,
    /// Source `.dmk` `shot <name>` identifier (`""` if unnamed).
    pub shot_name: String,
    /// Analytical world-space velocity vector of the bullet at `t_hit` (blocks/sec).
    pub velocity: Vec3,
    /// Underlying continuous-time contact.
    pub contact: EntityContact,
}

/// Authoritative per-cast voxel terrain impact event.
#[derive(Clone, Debug, PartialEq)]
pub struct CastWallHit {
    /// Cast that produced this wall impact.
    pub cast_id: CastId,
    /// Optional MC entity ID of the caster (`-1` if none).
    pub caster_entity_id: i32,
    /// Local unit index within the cast.
    pub unit_id: u32,
    /// Source `.dmk` `shot <name>` identifier (`""` if unnamed).
    pub shot_name: String,
    /// Analytical world-space velocity vector of the bullet at `t_hit` (blocks/sec).
    pub velocity: Vec3,
    /// Global simulation timestamp of the wall contact.
    pub t_hit: SimTime,
    /// World-space contact position on the voxel surface.
    pub position: Vec3,
}

/// Unified server-side simulation event emitted during tick advancement and combat queries.
#[derive(Clone, Debug, PartialEq)]
pub enum SimEvent {
    /// An active cast naturally expired or was cancelled.
    CastEnded {
        /// Cast that ended.
        cast_id: CastId,
        /// `true` if cancelled early, `false` if naturally expired.
        cancelled: bool,
    },
    /// A bullet unit struck a living entity's core hitbox.
    BulletHit(CastEntityHit),
    /// A bullet unit grazed a player's outer graze radius (deduplicated per unit & player).
    Graze(CastEntityHit),
    /// A `HitPolicy::Despawn` bullet unit struck a solid voxel block.
    WallHit(CastWallHit),
}

struct ServerCast {
    cast_id: CastId,
    spell_id: SpellId,
    t_origin: SimTime,
    t_expire: SimTime,
    origin: Vec3,
    yaw_rad: f32,
    pitch_rad: f32,
    local_bounds: Option<Aabb3>,
    world_bounds: Option<Aabb3>,
    visibility_range: f32,
    collidable: bool,
    caster_entity_id: i32,
    target_entity_id: i32,
    history: Vec<CastControlOp>,
    subscribers: HashSet<PlayerId>,
    /// Deduplication table for `(local_unit_id, entity_id)` graze events.
    grazed_pairs: HashSet<(u32, u64)>,
    /// Deduplication table for local unit IDs that have already fired a wall hit event.
    wall_hit_units: HashSet<u32>,
    /// Lazily instantiated ONLY when `collidable` is true and at least one entity intersects `world_bounds`,
    /// or when `is_dynamic` is true and trigger evaluation is required.
    sim_world: Option<SimulationWorld>,
    barrier: WallBarrier,
    replay: ReplayLog,
    replay_synced_len: usize,
    is_dynamic: bool,
}

impl ServerCast {
    fn ensure_sim_world(
        &mut self,
        spells: &SpellRegistry,
        bindings: &HostBindings,
    ) -> Result<(), BridgeError> {
        if self.sim_world.is_none() {
            let asset = spells.get(self.spell_id)?;
            let mut world = SimulationWorld::new();
            for entry in &asset.manifest.bindings {
                if entry.kind == BindingKind::Anchor
                    && let Some(val) = bindings.resolve(BindingKind::Anchor, &entry.symbol)
                {
                    world.ensure_anchor_slot(AnchorId(val.max(0.0).round() as u32))?;
                }
            }
            let kir = asset.resolve_kir_for_cast(self.cast_id, bindings)?;
            world.load_kir_program_with_origin(
                &kir,
                bindings,
                ProgramOrigin::FixedPose {
                    origin: self.origin,
                    yaw_rad: f64::from(self.yaw_rad),
                    pitch_rad: f64::from(self.pitch_rad),
                },
            )?;
            for op in &self.history {
                apply_control_to_world(&mut world, op, self.t_origin)?;
            }
            self.sim_world = Some(world);
        }
        Ok(())
    }

    fn apply_control(&mut self, op: CastControlOp) -> Result<(), BridgeError> {
        if let CastControlOp::CancelCast { t_kill } = op {
            self.t_expire = self.t_expire.min(t_kill);
        }
        if let Some(world) = self.sim_world.as_mut() {
            apply_control_to_world(world, &op, self.t_origin)?;
        }
        if let CastControlOp::AnchorUpdate {
            anchor_id,
            position,
            ..
        } = op
        {
            expand_bounds_for_anchor(&mut self.world_bounds, self.local_bounds, position);
            // Keep Late-Join history O(1) bounded per anchor slot by replacing prior pose sample.
            self.history.retain(|prev| {
                !matches!(prev, CastControlOp::AnchorUpdate { anchor_id: prev_id, .. } if *prev_id == anchor_id)
            });
        }
        self.history.push(op);
        Ok(())
    }

    fn has_sim_world(&self) -> bool {
        self.sim_world.is_some()
    }
}

struct ServerDimension {
    dim_id: DimensionId,
    kiseki_tick: u64,
    env: VoxelEnvironmentSnapshot,
    pending_deltas: Vec<VoxelDelta>,
    casts: HashMap<CastId, ServerCast>,
}

impl ServerDimension {
    fn new(dim_id: DimensionId, cfg: &ServerConfig) -> Self {
        Self {
            dim_id,
            kiseki_tick: 0,
            env: VoxelEnvironmentSnapshot::new(cfg.region_size, cfg.dirty_rate_budget),
            pending_deltas: Vec::new(),
            casts: HashMap::new(),
        }
    }

    fn flush_voxel_deltas(&mut self) -> u64 {
        if self.pending_deltas.is_empty() {
            return self.env.world_epoch();
        }
        let epoch = self.env.apply_delta_batch(&self.pending_deltas);
        self.pending_deltas.clear();
        epoch
    }

    fn sim_time(&self) -> SimTime {
        mc_tick_to_sim_time(self.kiseki_tick as i64, 0.0)
    }
}

/// Headless authoritative server scheduler (zero `kiseki-render` dependency).
pub struct ServerScheduler {
    config: ServerConfig,
    spells: SpellRegistry,
    host_bindings: HostBindings,
    dimensions: HashMap<DimensionId, ServerDimension>,
    next_cast_id: u64,
}

impl ServerScheduler {
    /// Creates a new headless server scheduler with `config`.
    pub fn new(config: ServerConfig) -> Self {
        Self {
            config,
            spells: SpellRegistry::new(),
            host_bindings: HostBindings::new(),
            dimensions: HashMap::new(),
            next_cast_id: 1,
        }
    }

    /// Sets the symbolic [`HostBindings`] (e.g. Studio asset atlas IDs) used when loading `.kir`.
    pub fn set_host_bindings(&mut self, bindings: HostBindings) {
        self.host_bindings = bindings;
    }

    /// Creates a server scheduler with standard Minecraft `16x16x16` settings.
    pub fn minecraft_standard() -> Result<Self, BridgeError> {
        Ok(Self::new(ServerConfig::minecraft_standard()?))
    }

    /// Returns mutable access to the server's [`SpellRegistry`].
    pub fn spells_mut(&mut self) -> &mut SpellRegistry {
        &mut self.spells
    }

    /// Returns shared access to the server's [`SpellRegistry`].
    pub fn spells(&self) -> &SpellRegistry {
        &self.spells
    }

    /// Builds a [`SyncPacket::RegisterSpell`] payload carrying `spell_id`'s `.kir` bytecode
    /// (plus `.dmk` source if parameterized) and its resolved manifest host bindings.
    pub fn spell_register_packet(&self, spell_id: SpellId) -> Result<SyncPacket, BridgeError> {
        let asset = self.spells.get(spell_id)?;
        let mut bindings = Vec::new();
        for entry in &asset.manifest.bindings {
            if let Some(val) = self.host_bindings.resolve(entry.kind, &entry.symbol) {
                let kind_tag = match entry.kind {
                    BindingKind::Asset => 0u8,
                    BindingKind::Material => 1u8,
                    BindingKind::Parameter => 2u8,
                    BindingKind::Anchor => 3u8,
                };
                bindings.push((kind_tag, entry.symbol.clone(), val));
            }
        }
        Ok(SyncPacket::RegisterSpell {
            spell_id,
            kir_bytes: asset.kir_bytes.to_vec(),
            dmk_source: asset.dmk_source.as_deref().map(str::to_owned),
            bindings,
        })
    }

    /// Ensures `dim_id` is initialized.
    pub fn ensure_dimension(&mut self, dim_id: DimensionId) {
        self.dimensions
            .entry(dim_id)
            .or_insert_with(|| ServerDimension::new(dim_id, &self.config));
    }

    /// Unloads `dim_id` and drops all its casts and terrain snapshots.
    pub fn unload_dimension(&mut self, dim_id: DimensionId) -> bool {
        self.dimensions.remove(&dim_id).is_some()
    }

    /// Stages a single voxel edit in `dim_id` for the next batched tick flush.
    pub fn stage_voxel_delta(
        &mut self,
        dim_id: DimensionId,
        x: i32,
        y: i32,
        z: i32,
        solid: bool,
    ) {
        self.ensure_dimension(dim_id);
        if let Some(dim) = self.dimensions.get_mut(&dim_id) {
            dim.pending_deltas.push(VoxelDelta { x, y, z, solid });
        }
    }

    /// Casts a registered spell in `spec.dim_id` without instantiating `SimulationWorld`.
    ///
    /// Subscribers receive `EnterCast` on the next [`Self::sync_player_aoi`] call.
    pub fn cast_spell(&mut self, spec: CastSpec) -> Result<CastId, BridgeError> {
        let asset = self.spells.get(spec.spell_id)?;
        let check = asset.check_bindings(&self.host_bindings);
        if !check.is_ok() {
            return Err(BridgeError::MissingBindings {
                spell_id: spec.spell_id.0,
                summary: check.missing_summary(),
            });
        }
        let (yaw_rad, pitch_rad) = asset.pose.filter_angles(spec.yaw_rad, spec.pitch_rad);
        let local_bounds = asset.local_bounds;
        let world_bounds =
            asset.world_bounds_at_pose(spec.origin, f64::from(yaw_rad), f64::from(pitch_rad));
        let max_end_time = asset.max_end_time;

        let is_dynamic = asset.is_dynamic;
        self.ensure_dimension(spec.dim_id);
        let dim = self
            .dimensions
            .get_mut(&spec.dim_id)
            .ok_or(BridgeError::DimensionNotFound(spec.dim_id.0))?;

        let cast_id = CastId(self.next_cast_id);
        self.next_cast_id = self.next_cast_id.saturating_add(1);
        let t_origin = dim.sim_time();
        let t_expire = if max_end_time.is_finite() {
            t_origin + max_end_time
        } else {
            f64::INFINITY
        };

        dim.casts.insert(
            cast_id,
            ServerCast {
                cast_id,
                spell_id: spec.spell_id,
                t_origin,
                t_expire,
                origin: spec.origin,
                yaw_rad,
                pitch_rad,
                local_bounds,
                world_bounds,
                visibility_range: spec.visibility_range,
                collidable: spec.collidable,
                caster_entity_id: spec.caster_entity_id,
                target_entity_id: -1,
                history: Vec::new(),
                subscribers: HashSet::new(),
                grazed_pairs: HashSet::new(),
                wall_hit_units: HashSet::new(),
                sim_world: None,
                barrier: WallBarrier::new(),
                replay: ReplayLog::new(),
                replay_synced_len: 0,
                is_dynamic,
            },
        );
        Ok(cast_id)
    }

    /// Applies a sparse control op to `cast_id` and emits targeted packets only to its current subscribers.
    pub fn apply_cast_control(
        &mut self,
        dim_id: DimensionId,
        cast_id: CastId,
        op: CastControlOp,
    ) -> Result<Vec<OutboundPacket>, BridgeError> {
        let dim = self
            .dimensions
            .get_mut(&dim_id)
            .ok_or(BridgeError::DimensionNotFound(dim_id.0))?;
        let cast = dim
            .casts
            .get_mut(&cast_id)
            .ok_or(BridgeError::CastNotFound(cast_id.0))?;

        cast.apply_control(op.clone())?;
        let packets = cast
            .subscribers
            .iter()
            .map(|&player_id| OutboundPacket {
                player_id,
                packet: SyncPacket::CastControl {
                    cast_id,
                    op: op.clone(),
                },
            })
            .collect();
        Ok(packets)
    }

    /// Advances `dim_id` by one server tick, flushes staged voxel deltas once, and garbage-collects
    /// expired casts (emitting `LeaveCast` to any remaining subscribers).
    pub fn advance_tick(
        &mut self,
        dim_id: DimensionId,
    ) -> Result<(u64, Vec<OutboundPacket>), BridgeError> {
        self.ensure_dimension(dim_id);
        let dim = self
            .dimensions
            .get_mut(&dim_id)
            .ok_or(BridgeError::DimensionNotFound(dim_id.0))?;

        dim.kiseki_tick = dim.kiseki_tick.saturating_add(1);
        let epoch = dim.flush_voxel_deltas();
        let now = dim.sim_time();

        let mut packets = Vec::new();
        let expired: Vec<CastId> = dim
            .casts
            .values()
            .filter(|cast| now > cast.t_expire)
            .map(|cast| cast.cast_id)
            .collect();

        for cast_id in expired {
            if let Some(cast) = dim.casts.remove(&cast_id) {
                for player_id in cast.subscribers {
                    packets.push(OutboundPacket {
                        player_id,
                        packet: SyncPacket::LeaveCast { cast_id },
                    });
                }
            }
        }

        Ok((epoch, packets))
    }

    /// Updates dual-radius visual AOI subscriptions for all `observers` in `dim_id`, returning
    /// only the differential `EnterCast` / `LeaveCast` packets needed.
    pub fn sync_player_aoi(
        &mut self,
        dim_id: DimensionId,
        observers: &[PlayerObserver],
    ) -> Result<Vec<OutboundPacket>, BridgeError> {
        let dim = self
            .dimensions
            .get_mut(&dim_id)
            .ok_or(BridgeError::DimensionNotFound(dim_id.0))?;

        let hysteresis = self.config.aoi_exit_hysteresis;
        let active_players: HashSet<PlayerId> = observers.iter().map(|o| o.player_id).collect();
        let mut outbound = Vec::new();

        for cast in dim.casts.values_mut() {
            // Drop disconnected / out-of-dimension players cleanly.
            cast.subscribers.retain(|pid| active_players.contains(pid));

            for obs in observers {
                let r_enter = obs.view_distance.min(f64::from(cast.visibility_range));
                let r_exit = r_enter + hysteresis;
                let dist = match cast.world_bounds {
                    Some(bounds) => distance_point_to_aabb(obs.position, bounds),
                    None => 0.0,
                };
                let is_sub = cast.subscribers.contains(&obs.player_id);

                if !is_sub && dist <= r_enter {
                    cast.subscribers.insert(obs.player_id);
                    outbound.push(OutboundPacket {
                        player_id: obs.player_id,
                        packet: SyncPacket::EnterCast {
                            cast_id: cast.cast_id,
                            dim_id: dim.dim_id,
                            spell_id: cast.spell_id,
                            t_origin: cast.t_origin,
                            origin: cast.origin,
                            yaw_rad: cast.yaw_rad,
                            pitch_rad: cast.pitch_rad,
                            visibility_range: cast.visibility_range,
                            history: cast.history.clone(),
                        },
                    });
                } else if is_sub && dist > r_exit {
                    cast.subscribers.remove(&obs.player_id);
                    outbound.push(OutboundPacket {
                        player_id: obs.player_id,
                        packet: SyncPacket::LeaveCast {
                            cast_id: cast.cast_id,
                        },
                    });
                }
            }
        }

        Ok(outbound)
    }

    /// Performs authoritative continuous-time hit detection for `entities` over `window`.
    ///
    /// Casts with `collidable == false` or whose `CastBounds` do not intersect any entity
    /// swept AABB are skipped in `O(1)` without ever instantiating a `SimulationWorld`.
    pub fn query_entity_hits(
        &mut self,
        dim_id: DimensionId,
        entities: &[EntityVolume],
        window: TimeInterval,
    ) -> Result<Vec<CastEntityHit>, BridgeError> {
        if entities.is_empty() {
            return Ok(Vec::new());
        }
        let dim = self
            .dimensions
            .get_mut(&dim_id)
            .ok_or(BridgeError::DimensionNotFound(dim_id.0))?;

        let window_dt = window.duration();
        let mut entity_aabbs: Vec<(usize, Aabb3)> = Vec::with_capacity(entities.len());
        for (idx, entity) in entities.iter().enumerate() {
            if let Some((lmin, lmax)) = entity.shape.bounding_aabb() {
                let p0 = entity.position;
                let p1 = Vec3::new(
                    p0.x + entity.velocity.x * window_dt,
                    p0.y + entity.velocity.y * window_dt,
                    p0.z + entity.velocity.z * window_dt,
                );
                let aabb = Aabb3::new(
                    Vec3::new(
                        p0.x.min(p1.x) + lmin.x,
                        p0.y.min(p1.y) + lmin.y,
                        p0.z.min(p1.z) + lmin.z,
                    ),
                    Vec3::new(
                        p0.x.max(p1.x) + lmax.x,
                        p0.y.max(p1.y) + lmax.y,
                        p0.z.max(p1.z) + lmax.z,
                    ),
                )?;
                entity_aabbs.push((idx, aabb));
            }
        }
        if entity_aabbs.is_empty() {
            return Ok(Vec::new());
        }

        let mut all_hits = Vec::new();
        let advancement = self.config.advancement;

        for cast in dim.casts.values_mut() {
            if !cast.collidable || window.end() < cast.t_origin || window.start() > cast.t_expire {
                continue;
            }

            let relevant_entities: Vec<EntityVolume> = entity_aabbs
                .iter()
                .filter(|(_, aabb)| match cast.world_bounds {
                    Some(bounds) => bounds.intersects(*aabb),
                    None => true,
                })
                .map(|&(idx, _)| entities[idx])
                .collect();

            if relevant_entities.is_empty() {
                continue;
            }

            let local_start = (window.start() - cast.t_origin).max(0.0);
            let local_end = (window.end() - cast.t_origin).max(local_start);
            let local_window = TimeInterval::new(local_start, local_end)?;

            cast.ensure_sim_world(&self.spells, &self.host_bindings)?;
            let Some(world) = cast.sim_world.as_ref() else {
                continue;
            };
            let raw_hits = query_entity_contacts_direct(
                world,
                &relevant_entities,
                local_window,
                &advancement,
            )?;

            for mut hit in raw_hits {
                if !unit_collides_with_walls(world, hit.unit)
                    || cast
                        .barrier
                        .is_alive(world, &dim.env, hit.unit, hit.t_hit, &advancement)?
                {
                    let shot_name = world.unit_shot_name(hit.unit).to_string();
                    let velocity = world
                        .eval_velocity_at(hit.unit, hit.t_hit)
                        .ok()
                        .flatten()
                        .unwrap_or(Vec3::ZERO);
                    hit.t_hit += cast.t_origin;
                    all_hits.push(CastEntityHit {
                        cast_id: cast.cast_id,
                        caster_entity_id: cast.caster_entity_id,
                        shot_name,
                        velocity,
                        contact: hit,
                    });
                }
            }
        }

        all_hits.sort_by(|a, b| {
            a.contact
                .t_hit
                .total_cmp(&b.contact.t_hit)
                .then_with(|| a.cast_id.cmp(&b.cast_id))
                .then_with(|| a.contact.entity_id.cmp(&b.contact.entity_id))
        });
        Ok(all_hits)
    }

    /// Returns the union world-space AABB of all active collidable or dynamic-trigger casts in
    /// `dim_id` (so `/kiseki preview` still runs `on wall_hit: reflect` and `homing` triggers
    /// while remaining non-damaging), or `None` if none are active.
    pub fn active_collidable_bounds(&self, dim_id: DimensionId) -> Option<Aabb3> {
        let dim = self.dimensions.get(&dim_id)?;
        let mut min_v = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut max_v = Vec3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        let mut any = false;
        for cast in dim.casts.values() {
            if !cast.collidable && !cast.is_dynamic {
                continue;
            }
            if let Some(b) = cast.world_bounds {
                any = true;
                min_v = Vec3::new(
                    min_v.x.min(b.min().x),
                    min_v.y.min(b.min().y),
                    min_v.z.min(b.min().z),
                );
                max_v = Vec3::new(
                    max_v.x.max(b.max().x),
                    max_v.y.max(b.max().y),
                    max_v.z.max(b.max().z),
                );
            }
        }
        if !any {
            return None;
        }
        Aabb3::new(min_v, max_v).ok()
    }

    /// Returns the continuous time window `[t_prev, t_now]` of the most recent server tick.
    pub fn current_tick_window(&self, dim_id: DimensionId) -> Option<TimeInterval> {
        let dim = self.dimensions.get(&dim_id)?;
        let now = dim.sim_time();
        let prev = (now - crate::clock::MC_TICK_DURATION_SECS).max(0.0);
        TimeInterval::new(prev, now).ok()
    }

    /// Performs authoritative continuous-time core hit AND deduplicated player graze detection
    /// over `window`. Returns `(hits, grazes)`.
    pub fn query_entity_hits_and_grazes(
        &mut self,
        dim_id: DimensionId,
        core_entities: &[EntityVolume],
        graze_entities: &[EntityVolume],
        window: TimeInterval,
        friendly_fire: bool,
    ) -> Result<(Vec<CastEntityHit>, Vec<CastEntityHit>), BridgeError> {
        self.query_entity_hits_and_grazes_with_allies(
            dim_id,
            core_entities,
            graze_entities,
            &[],
            window,
            friendly_fire,
        )
    }

    /// Same as [`Self::query_entity_hits_and_grazes`], letting projectiles pass cleanly through
    /// allied entities in `ally_pairs` (no hit, no despawn, no graze) when `friendly_fire == false`.
    pub fn query_entity_hits_and_grazes_with_allies(
        &mut self,
        dim_id: DimensionId,
        core_entities: &[EntityVolume],
        graze_entities: &[EntityVolume],
        ally_pairs: &[(i32, i32)],
        window: TimeInterval,
        friendly_fire: bool,
    ) -> Result<(Vec<CastEntityHit>, Vec<CastEntityHit>), BridgeError> {
        if core_entities.is_empty() && graze_entities.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let dim = self
            .dimensions
            .get_mut(&dim_id)
            .ok_or(BridgeError::DimensionNotFound(dim_id.0))?;

        let window_dt = window.duration();
        let build_aabbs = |list: &[EntityVolume]| -> Result<Vec<(usize, Aabb3)>, BridgeError> {
            let mut out = Vec::with_capacity(list.len());
            for (idx, entity) in list.iter().enumerate() {
                if let Some((lmin, lmax)) = entity.shape.bounding_aabb() {
                    let p0 = entity.position;
                    let p1 = Vec3::new(
                        p0.x + entity.velocity.x * window_dt,
                        p0.y + entity.velocity.y * window_dt,
                        p0.z + entity.velocity.z * window_dt,
                    );
                    let aabb = Aabb3::new(
                        Vec3::new(
                            p0.x.min(p1.x) + lmin.x,
                            p0.y.min(p1.y) + lmin.y,
                            p0.z.min(p1.z) + lmin.z,
                        ),
                        Vec3::new(
                            p0.x.max(p1.x) + lmax.x,
                            p0.y.max(p1.y) + lmax.y,
                            p0.z.max(p1.z) + lmax.z,
                        ),
                    )?;
                    out.push((idx, aabb));
                }
            }
            Ok(out)
        };

        let core_aabbs = build_aabbs(core_entities)?;
        let graze_aabbs = build_aabbs(graze_entities)?;
        let advancement = self.config.advancement;

        let mut all_hits = Vec::new();
        let mut all_grazes = Vec::new();

        for cast in dim.casts.values_mut() {
            if !cast.collidable || window.end() < cast.t_origin || window.start() > cast.t_expire {
                continue;
            }
            let caster_id = cast.caster_entity_id;
            let filter_list =
                |list: &[EntityVolume], aabbs: &[(usize, Aabb3)]| -> Vec<EntityVolume> {
                    aabbs
                        .iter()
                        .filter(|&(idx, aabb)| {
                            let eid = list[*idx].entity_id;
                            if !friendly_fire
                                && caster_id >= 0
                                && (eid == caster_id as u64
                                    || ally_pairs.contains(&(caster_id, eid as i32)))
                            {
                                return false;
                            }
                            match cast.world_bounds {
                                Some(bounds) => bounds.intersects(*aabb),
                                None => true,
                            }
                        })
                        .map(|&(idx, _)| list[idx])
                        .collect()
                };

            let rel_core = filter_list(core_entities, &core_aabbs);
            let rel_graze = filter_list(graze_entities, &graze_aabbs);
            if rel_core.is_empty() && rel_graze.is_empty() {
                continue;
            }

            let local_start = (window.start() - cast.t_origin).max(0.0);
            let local_end = (window.end() - cast.t_origin).max(local_start);
            let local_window = TimeInterval::new(local_start, local_end)?;

            cast.ensure_sim_world(&self.spells, &self.host_bindings)?;
            let Some(world) = cast.sim_world.as_ref() else {
                continue;
            };

            let mut hit_pairs: HashSet<(u32, u64)> = HashSet::new();
            if !rel_core.is_empty() {
                let raw_hits =
                    query_entity_contacts_direct(world, &rel_core, local_window, &advancement)?;
                for mut hit in raw_hits {
                    if !unit_collides_with_walls(world, hit.unit)
                        || cast
                            .barrier
                            .is_alive(world, &dim.env, hit.unit, hit.t_hit, &advancement)?
                    {
                        hit_pairs.insert((hit.unit.0, hit.entity_id));
                        let shot_name = world.unit_shot_name(hit.unit).to_string();
                        let velocity = world
                            .eval_velocity_at(hit.unit, hit.t_hit)
                            .ok()
                            .flatten()
                            .unwrap_or(Vec3::ZERO);
                        hit.t_hit += cast.t_origin;
                        all_hits.push(CastEntityHit {
                            cast_id: cast.cast_id,
                            caster_entity_id: cast.caster_entity_id,
                            shot_name,
                            velocity,
                            contact: hit,
                        });
                    }
                }
            }

            if !rel_graze.is_empty() {
                let raw_grazes =
                    query_entity_contacts_direct(world, &rel_graze, local_window, &advancement)?;
                for mut g in raw_grazes {
                    let pair = (g.unit.0, g.entity_id);
                    if hit_pairs.contains(&pair) || cast.grazed_pairs.contains(&pair) {
                        continue;
                    }
                    if !unit_collides_with_walls(world, g.unit)
                        || cast
                            .barrier
                            .is_alive(world, &dim.env, g.unit, g.t_hit, &advancement)?
                    {
                        cast.grazed_pairs.insert(pair);
                        let shot_name = world.unit_shot_name(g.unit).to_string();
                        let velocity = world
                            .eval_velocity_at(g.unit, g.t_hit)
                            .ok()
                            .flatten()
                            .unwrap_or(Vec3::ZERO);
                        g.t_hit += cast.t_origin;
                        all_grazes.push(CastEntityHit {
                            cast_id: cast.cast_id,
                            caster_entity_id: cast.caster_entity_id,
                            shot_name,
                            velocity,
                            contact: g,
                        });
                    }
                }
            }
        }

        Ok((all_hits, all_grazes))
    }

    /// Detects newly occurring voxel terrain impacts for active collidable `HitPolicy::Despawn`
    /// units over `window`, deduplicated per unit.
    ///
    /// Fast-paths to empty when no solid voxels have been staged (`world_epoch == 0`).
    pub fn query_wall_hits(
        &mut self,
        dim_id: DimensionId,
        window: TimeInterval,
    ) -> Result<Vec<CastWallHit>, BridgeError> {
        let Some(dim) = self.dimensions.get_mut(&dim_id) else {
            return Ok(Vec::new());
        };
        if dim.env.world_epoch() == 0 {
            return Ok(Vec::new());
        }
        let advancement = self.config.advancement;
        let mut wall_hits = Vec::new();

        for cast in dim.casts.values_mut() {
            if !cast.collidable || window.end() < cast.t_origin || window.start() > cast.t_expire {
                continue;
            }
            cast.ensure_sim_world(&self.spells, &self.host_bindings)?;
            let Some(world) = cast.sim_world.as_ref() else {
                continue;
            };
            let local_start = (window.start() - cast.t_origin).max(0.0);
            let local_end = (window.end() - cast.t_origin).max(local_start);
            let units = world.units();
            let unit_count = units.len();

            for raw_idx in 0..unit_count {
                if units.hit_policy[raw_idx] != kiseki_ir::HitPolicy::Despawn {
                    continue;
                }
                let uid = raw_idx as u32;
                let unit = UnitId(uid);
                // Only `wall: despawn` units report wall-despawn impacts (`wall: pass` passes
                // through terrain on both client and server; `on wall_hit: reflect` is handled
                // analytically by `step_triggers`).
                if units.wall_policy[raw_idx] != WallPolicy::Despawn {
                    continue;
                }
                if world
                    .unit_triggers(unit)
                    .iter()
                    .any(|r| matches!(r, TriggerRule::WallReflect { .. }))
                {
                    continue;
                }
                if cast.wall_hit_units.contains(&uid) {
                    continue;
                }
                let t_birth = units.t_birth[raw_idx];
                let t_death = units.t_raw_death[raw_idx].min(units.t_kill[raw_idx]);
                if t_birth > local_end || t_death <= local_start {
                    continue;
                }
                let hit = cast.barrier.resolve_wall_hit(
                    world,
                    &dim.env,
                    unit,
                    t_birth,
                    local_end,
                    &advancement,
                )?;
                if let Some(contact) = hit
                    && contact.t_hit <= local_end
                {
                    cast.wall_hit_units.insert(uid);
                    let shot_name = world.unit_shot_name(unit).to_string();
                    let velocity = world
                        .eval_velocity_at(unit, contact.t_hit)
                        .ok()
                        .flatten()
                        .unwrap_or(Vec3::ZERO);
                    wall_hits.push(CastWallHit {
                        cast_id: cast.cast_id,
                        caster_entity_id: cast.caster_entity_id,
                        unit_id: uid,
                        shot_name,
                        velocity,
                        t_hit: contact.t_hit + cast.t_origin,
                        position: contact.position,
                    });
                }
            }
        }

        Ok(wall_hits)
    }

    /// Runs continuous-time hit, graze, and voxel wall-impact queries for `dim_id` over `window`,
    /// returning all detected events in a single unified [`SimEvent`] stream
    /// (grazes, wall impacts, then entity hits).
    pub fn query_combat_events(
        &mut self,
        dim_id: DimensionId,
        core_entities: &[EntityVolume],
        graze_entities: &[EntityVolume],
        window: TimeInterval,
        friendly_fire: bool,
    ) -> Result<Vec<SimEvent>, BridgeError> {
        self.query_combat_events_with_allies(
            dim_id,
            core_entities,
            graze_entities,
            &[],
            window,
            friendly_fire,
        )
    }

    /// Same as [`Self::query_combat_events`], excluding allied entities in `ally_pairs` when
    /// `friendly_fire == false` so projectiles pass cleanly through teammates and pets.
    pub fn query_combat_events_with_allies(
        &mut self,
        dim_id: DimensionId,
        core_entities: &[EntityVolume],
        graze_entities: &[EntityVolume],
        ally_pairs: &[(i32, i32)],
        window: TimeInterval,
        friendly_fire: bool,
    ) -> Result<Vec<SimEvent>, BridgeError> {
        let (hits, grazes) = self.query_entity_hits_and_grazes_with_allies(
            dim_id,
            core_entities,
            graze_entities,
            ally_pairs,
            window,
            friendly_fire,
        )?;
        let wall_hits = self.query_wall_hits(dim_id, window)?;
        let mut events = Vec::with_capacity(grazes.len() + wall_hits.len() + hits.len());
        events.extend(grazes.into_iter().map(SimEvent::Graze));
        events.extend(wall_hits.into_iter().map(SimEvent::WallHit));
        events.extend(hits.into_iter().map(SimEvent::BulletHit));
        Ok(events)
    }

    /// Returns distinct `caster_entity_id >= 0` values across active casts in `dim_id`.
    pub fn active_caster_ids(&self, dim_id: DimensionId) -> Vec<i32> {
        let Some(dim) = self.dimensions.get(&dim_id) else {
            return Vec::new();
        };
        let mut ids: Vec<i32> = dim
            .casts
            .values()
            .filter_map(|c| (c.caster_entity_id >= 0).then_some(c.caster_entity_id))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Evaluates all server-authoritative declarative triggers (`on time`, `homing`, `on enter/exit`,
    /// and `on wall_hit: reflect` against live voxel terrain) for dynamic casts in `dim_id` up to
    /// `window.end()`, returning compact [`SyncPacket::CastControl`] deltas to broadcast to clients.
    pub fn step_triggers(
        &mut self,
        dim_id: DimensionId,
        snapshots: &[EntitySnapshot],
        window: TimeInterval,
    ) -> Result<Vec<SyncPacket>, BridgeError> {
        self.step_triggers_with_allies(dim_id, snapshots, &[], window)
    }

    /// Same as [`Self::step_triggers`], also injecting per-cast `ally` snapshots and excluding
    /// allies from automatic `target` selection based on host `(caster_id, ally_id)` pairs
    /// (e.g. Minecraft's `Entity.isAlliedTo(caster)`).
    pub fn step_triggers_with_allies(
        &mut self,
        dim_id: DimensionId,
        snapshots: &[EntitySnapshot],
        ally_pairs: &[(i32, i32)],
        window: TimeInterval,
    ) -> Result<Vec<SyncPacket>, BridgeError> {
        let Some(dim) = self.dimensions.get_mut(&dim_id) else {
            return Ok(Vec::new());
        };
        let advancement = self.config.advancement;
        let mut packets = Vec::new();

        for cast in dim.casts.values_mut() {
            if !cast.is_dynamic || window.end() < cast.t_origin || window.start() > cast.t_expire {
                continue;
            }
            cast.ensure_sim_world(&self.spells, &self.host_bindings)?;
            let Some(world) = cast.sim_world.as_mut() else {
                continue;
            };
            if !world.has_triggers() {
                continue;
            }
            let local_end = (window.end() - cast.t_origin).max(0.0);
            let needs_entities = (0..world.units().len()).any(|raw| {
                world.unit_triggers(UnitId(raw as u32)).iter().any(|r| {
                    matches!(
                        r,
                        TriggerRule::Homing { .. } | TriggerRule::Proximity { .. }
                    )
                })
            });
            if needs_entities {
                let cast_snaps = build_cast_entity_snapshots(
                    cast.origin,
                    cast.yaw_rad,
                    cast.pitch_rad,
                    cast.caster_entity_id,
                    cast.target_entity_id,
                    snapshots,
                    ally_pairs,
                );
                for snap in &cast_snaps {
                    let _ = world.record_entity_snapshot(local_end, snap.clone());
                }
                let wire_snaps: Vec<WireEntitySnapshot> = cast_snaps
                    .iter()
                    .map(|s| WireEntitySnapshot {
                        id: s.id,
                        tag: s.tag.clone(),
                        position: s.position,
                        velocity: s.velocity,
                    })
                    .collect();
                let op = CastControlOp::EntitySnapshotsBatch {
                    t_sample: window.end(),
                    snapshots: wire_snaps,
                };
                cast.history.push(op.clone());
                packets.push(SyncPacket::CastControl {
                    cast_id: cast.cast_id,
                    op,
                });
            }

            let _ = world.evaluate_triggers_up_to(
                &mut dim.env,
                &mut cast.barrier,
                &advancement,
                local_end,
                &mut cast.replay,
            )?;

            let events = cast.replay.events();
            if events.len() > cast.replay_synced_len {
                let mut batched_transitions: Vec<CompactTransition> = Vec::new();
                let mut batched_kills: Vec<u32> = Vec::new();
                let t_base = window.end();

                for ev in &events[cast.replay_synced_len..] {
                    match &ev.kind {
                        HostEventKind::Unit(UnitEvent::Transition {
                            unit,
                            reason,
                            next_trajectory,
                            next_header,
                        }) => {
                            // Deterministic `Timer`, `Homing`, and `Proximity` triggers are evaluated
                            // identically on clients from `t_origin` + `EntitySnapshotsBatch` (O(1) bandwidth).
                            // Only server-only terrain/host transitions (`WallReflect`, `WorldScript`, `Host`)
                            // are replicated via compact batched transitions.
                            if matches!(
                                reason,
                                TransitionReason::WallReflect
                                    | TransitionReason::WorldScript
                                    | TransitionReason::Host
                            ) {
                                let t_split = ev.t + cast.t_origin;
                                let include_appearance =
                                    !matches!(reason, TransitionReason::WallReflect);
                                batched_transitions.push(CompactTransition {
                                    unit_id: unit.0,
                                    dt_offset: (t_split - t_base) as f32,
                                    trajectory: *next_trajectory,
                                    color_rgba: include_appearance
                                        .then_some(next_header.appearance.base_color),
                                    emissive: include_appearance
                                        .then_some(next_header.appearance.base_emissive),
                                });
                            }
                        }
                        HostEventKind::Unit(UnitEvent::Kill { unit }) => {
                            batched_kills.push(unit.0);
                        }
                        _ => {}
                    }
                }
                cast.replay_synced_len = events.len();

                if !batched_transitions.is_empty() {
                    let op = CastControlOp::UnitTransitionsBatch {
                        t_base,
                        items: batched_transitions,
                    };
                    cast.history.push(op.clone());
                    packets.push(SyncPacket::CastControl {
                        cast_id: cast.cast_id,
                        op,
                    });
                }
                if !batched_kills.is_empty() {
                    let op = CastControlOp::KillUnitsBatch {
                        t_kill: t_base,
                        local_unit_ids: batched_kills,
                    };
                    cast.history.push(op.clone());
                    packets.push(SyncPacket::CastControl {
                        cast_id: cast.cast_id,
                        op,
                    });
                }
            }
        }

        Ok(packets)
    }

    /// Updates a dynamic world-space anchor pose on `cast_id` and returns a [`SyncPacket::CastControl`]
    /// to broadcast to clients in `dim_id`.
    pub fn update_anchor(
        &mut self,
        dim_id: DimensionId,
        cast_id: CastId,
        anchor_id: u32,
        position: Vec3,
        velocity: Vec3,
    ) -> Result<Option<SyncPacket>, BridgeError> {
        self.update_anchor_inner(dim_id, cast_id, anchor_id, position, velocity, None)
    }

    /// Updates a dynamic world-space anchor pose including live orientation `(yaw_rad, pitch_rad)`.
    pub fn update_anchor_pose(
        &mut self,
        dim_id: DimensionId,
        cast_id: CastId,
        anchor_id: u32,
        position: Vec3,
        velocity: Vec3,
        yaw_rad: f32,
        pitch_rad: f32,
    ) -> Result<Option<SyncPacket>, BridgeError> {
        self.update_anchor_inner(
            dim_id,
            cast_id,
            anchor_id,
            position,
            velocity,
            Some([yaw_rad, pitch_rad]),
        )
    }

    fn update_anchor_inner(
        &mut self,
        dim_id: DimensionId,
        cast_id: CastId,
        anchor_id: u32,
        position: Vec3,
        velocity: Vec3,
        orientation: Option<[f32; 2]>,
    ) -> Result<Option<SyncPacket>, BridgeError> {
        let Some(dim) = self.dimensions.get_mut(&dim_id) else {
            return Ok(None);
        };
        let t_sample = dim.sim_time();
        let Some(cast) = dim.casts.get_mut(&cast_id) else {
            return Ok(None);
        };
        let op = CastControlOp::AnchorUpdate {
            anchor_id,
            t_sample,
            position,
            velocity,
            orientation,
        };
        cast.apply_control(op.clone())?;
        Ok(Some(SyncPacket::CastControl { cast_id, op }))
    }

    /// Returns a `ClockSync` packet for `dim_id`.
    pub fn clock_sync_packet(&self, dim_id: DimensionId) -> Result<SyncPacket, BridgeError> {
        let dim = self
            .dimensions
            .get(&dim_id)
            .ok_or(BridgeError::DimensionNotFound(dim_id.0))?;
        Ok(SyncPacket::ClockSync {
            dim_id,
            server_tick: dim.kiseki_tick,
            server_time: dim.sim_time(),
        })
    }

    /// Returns whether `cast_id` has lazily instantiated a server `SimulationWorld`.
    pub fn cast_has_sim_world(&self, dim_id: DimensionId, cast_id: CastId) -> bool {
        self.dimensions
            .get(&dim_id)
            .and_then(|d| d.casts.get(&cast_id))
            .is_some_and(ServerCast::has_sim_world)
    }

    /// Returns the number of active casts in `dim_id`.
    pub fn active_cast_count(&self, dim_id: DimensionId) -> usize {
        self.dimensions
            .get(&dim_id)
            .map_or(0, |d| d.casts.len())
    }

    /// Returns the current `world_epoch` of `dim_id`.
    pub fn world_epoch(&self, dim_id: DimensionId) -> u64 {
        self.dimensions
            .get(&dim_id)
            .map_or(0, |d| d.env.world_epoch())
    }
}

fn apply_control_to_world(
    world: &mut SimulationWorld,
    op: &CastControlOp,
    t_origin: SimTime,
) -> Result<(), BridgeError> {
    match op {
        CastControlOp::CancelCast { t_kill } => {
            let local_t = (*t_kill - t_origin).max(0.0);
            for raw_idx in 0..world.units().len() {
                let _ = world.kill_unit(UnitId(raw_idx as u32), local_t);
            }
        }
        CastControlOp::ClearVolume {
            center,
            radius,
            t_kill,
            mask,
        } => {
            let local_t = (*t_kill - t_origin).max(0.0);
            let r_sq = radius * radius;
            let mut to_kill = Vec::new();
            for raw_idx in 0..world.units().len() {
                if (world.units().collision_group[raw_idx] & mask) == 0 {
                    continue;
                }
                let unit = UnitId(raw_idx as u32);
                if let Some(pos) = world.eval_position_at(unit, local_t)? {
                    let d = pos - *center;
                    if d.x * d.x + d.y * d.y + d.z * d.z <= r_sq {
                        to_kill.push(unit);
                    }
                }
            }
            for unit in to_kill {
                let _ = world.kill_unit(unit, local_t);
            }
        }
        CastControlOp::KillUnitsBatch {
            t_kill,
            local_unit_ids,
        } => {
            let local_t = (*t_kill - t_origin).max(0.0);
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
            let local_t = (*t_sample - t_origin).max(0.0);
            let aid = AnchorId(*anchor_id);
            world.ensure_anchor_slot(aid)?;
            let traj = TrajectoryPrimitive::Linear {
                origin: *position,
                velocity: *velocity,
            };
            match orientation {
                Some([yaw, pitch]) => {
                    world.update_anchor_pose(aid, local_t, traj, f64::from(*yaw), f64::from(*pitch))?;
                }
                None => {
                    world.update_anchor(aid, local_t, traj)?;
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
            let local_t = (*t_split - t_origin).max(0.0);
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
            let local_t = (*t_sample - t_origin).max(0.0);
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
                let local_t = (*t_base + f64::from(item.dt_offset) - t_origin).max(0.0);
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
    }
    Ok(())
}

/// Expands `world_bounds` to enclose `local_bounds` translated by a moving dynamic anchor position.
pub(crate) fn expand_bounds_for_anchor(
    world_bounds: &mut Option<Aabb3>,
    local_bounds: Option<Aabb3>,
    anchor_pos: Vec3,
) {
    let shifted = match local_bounds {
        Some(lb) => Aabb3::new(lb.min() + anchor_pos, lb.max() + anchor_pos).ok(),
        None => Aabb3::new(
            anchor_pos - Vec3::new(32.0, 32.0, 32.0),
            anchor_pos + Vec3::new(32.0, 32.0, 32.0),
        )
        .ok(),
    };
    let Some(s) = shifted else {
        return;
    };
    *world_bounds = match *world_bounds {
        Some(cur) => Aabb3::new(
            Vec3::new(
                cur.min().x.min(s.min().x),
                cur.min().y.min(s.min().y),
                cur.min().z.min(s.min().z),
            ),
            Vec3::new(
                cur.max().x.max(s.max().x),
                cur.max().y.max(s.max().y),
                cur.max().z.max(s.max().z),
            ),
        )
        .ok()
        .or(Some(s)),
        None => Some(s),
    };
}

/// Builds per-cast entity snapshots with unified `caster`, `ally`, and `target` semantics:
/// - `caster`: matches `caster_entity_id`, falling back to `origin`.
/// - `ally`: living entities matching `(caster_entity_id, entity_id)` in `ally_pairs`.
/// - `target`: explicit `target_entity_id` -> all `living` entities excluding `caster` and `ally`
///   (nearest chosen by `kiseki-core`) -> virtual target 12 blocks ahead along cast look direction.
fn build_cast_entity_snapshots(
    origin: Vec3,
    yaw_rad: f32,
    pitch_rad: f32,
    caster_entity_id: i32,
    target_entity_id: i32,
    snapshots: &[EntitySnapshot],
    ally_pairs: &[(i32, i32)],
) -> Vec<EntitySnapshot> {
    let mut out = Vec::with_capacity(snapshots.len() + 4);
    out.extend_from_slice(snapshots);

    let mut has_caster = false;
    if caster_entity_id >= 0 {
        let cid = caster_entity_id as u64;
        if let Some(s) = snapshots.iter().find(|s| s.id == cid) {
            out.push(
                EntitySnapshot::new("caster", s.position, s.velocity).with_id_and_bits(cid, 0),
            );
            has_caster = true;
        }
    }
    if !has_caster {
        out.push(
            EntitySnapshot::new("caster", origin, Vec3::ZERO)
                .with_id_and_bits(u64::MAX - 1, 0),
        );
    }

    let is_ally = |eid: u64| -> bool {
        caster_entity_id >= 0 && ally_pairs.contains(&(caster_entity_id, eid as i32))
    };
    if caster_entity_id >= 0 {
        let cid = caster_entity_id as u64;
        for s in snapshots {
            if s.tag == "living" && s.id != cid && is_ally(s.id) {
                out.push(
                    EntitySnapshot::new("ally", s.position, s.velocity).with_id_and_bits(s.id, 0),
                );
            }
        }
    }

    let mut has_target = false;
    if target_entity_id >= 0 {
        let tid = target_entity_id as u64;
        if let Some(s) = snapshots.iter().find(|s| s.id == tid) {
            out.push(
                EntitySnapshot::new("target", s.position, s.velocity).with_id_and_bits(tid, 0),
            );
            has_target = true;
        }
    }
    if !has_target {
        let caster_u64 = (caster_entity_id >= 0).then_some(caster_entity_id as u64);
        for s in snapshots {
            if s.tag == "living" && Some(s.id) != caster_u64 && !is_ally(s.id) {
                out.push(
                    EntitySnapshot::new("target", s.position, s.velocity).with_id_and_bits(s.id, 0),
                );
                has_target = true;
            }
        }
    }
    if !has_target {
        let yaw = f64::from(yaw_rad);
        let pitch = f64::from(pitch_rad);
        let cp = pitch.cos();
        let forward = Vec3::new(cp * yaw.cos(), pitch.sin(), cp * yaw.sin());
        let fallback_pos = Vec3::new(
            origin.x + forward.x * 12.0,
            origin.y + forward.y * 12.0,
            origin.z + forward.z * 12.0,
        );
        out.push(
            EntitySnapshot::new("target", fallback_pos, Vec3::ZERO).with_id_and_bits(u64::MAX, 0),
        );
    }
    out
}

/// Returns `true` if `unit` interacts with solid terrain (`wall: despawn` or `on wall_hit`).
///
/// Default `wall: pass` shots skip server `WallBarrier` checks so server hit/graze detection
/// stays 100% aligned with client rendering (no ghost bullets behind walls).
#[inline]
fn unit_collides_with_walls(world: &SimulationWorld, unit: UnitId) -> bool {
    world
        .units()
        .wall_policy
        .get(unit.0 as usize)
        .is_some_and(|&p| p == WallPolicy::Despawn)
        || world
            .unit_triggers(unit)
            .iter()
            .any(|r| matches!(r, TriggerRule::WallReflect { .. }))
}

#[inline]
fn distance_point_to_aabb(p: Vec3, aabb: Aabb3) -> f64 {
    let dx = if p.x < aabb.min().x {
        aabb.min().x - p.x
    } else if p.x > aabb.max().x {
        p.x - aabb.max().x
    } else {
        0.0
    };
    let dy = if p.y < aabb.min().y {
        aabb.min().y - p.y
    } else if p.y > aabb.max().y {
        p.y - aabb.max().y
    } else {
        0.0
    };
    let dz = if p.z < aabb.min().z {
        aabb.min().z - p.z
    } else if p.z > aabb.max().z {
        p.z - aabb.max().z
    } else {
        0.0
    };
    (dx * dx + dy * dy + dz * dz).sqrt()
}
