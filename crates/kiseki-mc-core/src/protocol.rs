//! Loader-agnostic compact binary SC synchronization protocol (`SyncPacket`).
//!
//! Minecraft mod adapters (NeoForge, Fabric) pass these encoded byte buffers through
//! `CustomPacketPayload` without duplicating field serialization logic.

use kiseki_core::{SimTime, Vec3};
use kiseki_ir::TrajectoryPrimitive;

use crate::error::BridgeError;
use crate::spell::SpellId;

/// Opaque numeric identifier for a Minecraft dimension.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DimensionId(pub u32);

/// Globally unique identifier for a single spell cast instance.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CastId(pub u64);

/// Opaque server-assigned player identifier used for AOI subscription routing.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PlayerId(pub u64);

/// Compact entity pose snapshot synced O(entities) for deterministic client-side
/// `homing` and `on enter`/`on exit` evaluation.
#[derive(Clone, Debug, PartialEq)]
pub struct WireEntitySnapshot {
    /// Host entity identifier.
    pub id: u64,
    /// Logical entity tag (`"living"`, `"player"`, or custom `.bindTag(...)` name).
    pub tag: String,
    /// World-space position at `t_sample`.
    pub position: Vec3,
    /// World-space velocity in blocks per second at `t_sample`.
    pub velocity: Vec3,
}

/// Compact per-unit transition item inside [`CastControlOp::UnitTransitionsBatch`].
#[derive(Clone, Debug, PartialEq)]
pub struct CompactTransition {
    /// Deterministic per-cast local `UnitId` raw index.
    pub unit_id: u32,
    /// Offset in seconds from the batch's `t_base` (`t_split = t_base + f64::from(dt_offset)`).
    pub dt_offset: f32,
    /// New closed-form trajectory active from `t_split`.
    pub trajectory: TrajectoryPrimitive,
    /// Optional updated RGBA color (`None` when unchanged, e.g. `WallReflect`).
    pub color_rgba: Option<[f32; 4]>,
    /// Optional updated emissive intensity (`None` when unchanged).
    pub emissive: Option<f32>,
}

/// Sparse control operation scoped to a single [`CastId`].
#[derive(Clone, Debug, PartialEq)]
pub enum CastControlOp {
    /// Truncates every unit in this cast at `t_kill`.
    CancelCast {
        /// Global simulation timestamp at which the cast ends.
        t_kill: SimTime,
    },
    /// Truncates units inside the world-space sphere `(center, radius)` matching `mask`.
    ClearVolume {
        /// Sphere center in world space.
        center: Vec3,
        /// Sphere radius in blocks.
        radius: f64,
        /// Global simulation timestamp at which cleared units die.
        t_kill: SimTime,
        /// Collision group mask selecting which units are cleared.
        mask: u32,
    },
    /// Truncates specific local unit indices within this cast at `t_kill`.
    KillUnitsBatch {
        /// Global simulation timestamp at which the listed units die.
        t_kill: SimTime,
        /// Deterministic per-cast local `UnitId` raw indices.
        local_unit_ids: Vec<u32>,
    },
    /// Updates a dynamic world-space anchor pose (analytically extrapolated via linear velocity),
    /// optionally including live orientation `(yaw_rad, pitch_rad)` filtered by the pattern's `pose:`.
    AnchorUpdate {
        /// Deterministic per-world `AnchorId` raw slot index.
        anchor_id: u32,
        /// Global simulation timestamp of the anchor sample.
        t_sample: SimTime,
        /// World-space anchor position at `t_sample`.
        position: Vec3,
        /// World-space anchor velocity in blocks per second.
        velocity: Vec3,
        /// Optional live `(yaw_rad, pitch_rad)` orientation in Kiseki coordinates.
        orientation: Option<[f32; 2]>,
    },
    /// Server-authoritative Copy-on-Time-Split transition (`on time`, `homing`, `enter`/`exit`,
    /// or `on wall_hit: reflect`) replicated deterministically to all subscribed clients.
    UnitTransition {
        /// Deterministic per-cast local `UnitId` raw index.
        unit_id: u32,
        /// Global simulation timestamp at which the new segment begins.
        t_split: SimTime,
        /// New closed-form trajectory active from `t_split`.
        trajectory: TrajectoryPrimitive,
        /// Updated RGBA appearance color.
        color_rgba: [f32; 4],
        /// Updated emissive intensity.
        emissive: f32,
    },
    /// O(entities) pose snapshot batch enabling deterministic client-side `homing` and
    /// `on enter`/`on exit` evaluation without per-bullet transition traffic.
    EntitySnapshotsBatch {
        /// Global simulation timestamp of the entity samples.
        t_sample: SimTime,
        /// Sampled target entities relevant to this cast.
        snapshots: Vec<WireEntitySnapshot>,
    },
    /// Compact batched transitions (e.g. `on wall_hit: reflect`) sharing one `cast_id` and
    /// `t_base`, omitting unchanged color/emissive fields and using compact `f32` linear encoding.
    UnitTransitionsBatch {
        /// Reference global simulation timestamp for per-item `dt_offset`.
        t_base: SimTime,
        /// Batched unit transitions.
        items: Vec<CompactTransition>,
    },
}

/// Server-to-client synchronization packet encoded as an opaque byte payload.
#[derive(Clone, Debug, PartialEq)]
pub enum SyncPacket {
    /// Periodic dimension clock calibration (`21` bytes).
    ClockSync {
        /// Target dimension.
        dim_id: DimensionId,
        /// Authoritative monotonic server Kiseki tick.
        server_tick: u64,
        /// Authoritative continuous simulation time in seconds.
        server_time: SimTime,
    },
    /// Subscribes a player to a cast (covers both initial cast and Late-Join).
    EnterCast {
        /// Unique cast identifier.
        cast_id: CastId,
        /// Target dimension.
        dim_id: DimensionId,
        /// Registered `.kir` spell identifier.
        spell_id: SpellId,
        /// Global simulation time at which local `tau = 0` begins.
        t_origin: SimTime,
        /// World-space cast origin.
        origin: Vec3,
        /// Cast horizontal yaw in radians (Kiseki canonical `+X` forward).
        yaw_rad: f32,
        /// Cast vertical pitch in radians (`+` pitches upward).
        pitch_rad: f32,
        /// Maximum visibility distance in blocks.
        visibility_range: f32,
        /// Sparse control events already recorded for this cast (for Late-Join parity).
        history: Vec<CastControlOp>,
    },
    /// Unsubscribes a player from a cast (`9` bytes); client drops memory and GPU slot immediately.
    LeaveCast {
        /// Cast identifier to unload.
        cast_id: CastId,
    },
    /// Incremental sparse control operation routed only to current subscribers of `cast_id`.
    CastControl {
        /// Target cast identifier.
        cast_id: CastId,
        /// Sparse control operation.
        op: CastControlOp,
    },
    /// Replicates a server-loaded `.kir` spell definition (and its resolved host bindings) to
    /// remote clients so they never need server datapacks installed locally.
    RegisterSpell {
        /// Stable server-assigned spell identifier referenced by subsequent `EnterCast` packets.
        spell_id: SpellId,
        /// Validated `.kir` bytecode payload.
        kir_bytes: Vec<u8>,
        /// Optional `.dmk` source retained when the pattern declares `import param` symbols.
        dmk_source: Option<String>,
        /// Resolved host bindings `(kind_tag, symbol, value)` (`0=Asset, 1=Material, 2=Parameter, 3=Anchor`).
        bindings: Vec<(u8, String, f64)>,
    },
}

const TAG_CLOCK_SYNC: u8 = 1;
const TAG_ENTER_CAST: u8 = 2;
const TAG_LEAVE_CAST: u8 = 3;
const TAG_CAST_CONTROL: u8 = 4;
const TAG_REGISTER_SPELL: u8 = 5;

const OP_CANCEL_CAST: u8 = 1;
const OP_CLEAR_VOLUME: u8 = 2;
const OP_KILL_UNITS_BATCH: u8 = 3;
const OP_ANCHOR_UPDATE: u8 = 4;
const OP_UNIT_TRANSITION: u8 = 5;
const OP_ENTITY_SNAPSHOTS_BATCH: u8 = 6;
const OP_UNIT_TRANSITIONS_BATCH: u8 = 7;

const TRAJ_STATIC: u8 = 0;
const TRAJ_LINEAR: u8 = 1;
const TRAJ_CONST_ACCEL: u8 = 2;
const TRAJ_CIRCULAR_ARC: u8 = 3;
const TRAJ_CUBIC_HERMITE: u8 = 4;

impl SyncPacket {
    /// Encodes this packet into a compact little-endian binary payload.
    pub fn encode(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(64);
        match self {
            Self::ClockSync {
                dim_id,
                server_tick,
                server_time,
            } => {
                buf.push(TAG_CLOCK_SYNC);
                buf.extend_from_slice(&dim_id.0.to_le_bytes());
                buf.extend_from_slice(&server_tick.to_le_bytes());
                buf.extend_from_slice(&server_time.to_le_bytes());
            }
            Self::EnterCast {
                cast_id,
                dim_id,
                spell_id,
                t_origin,
                origin,
                yaw_rad,
                pitch_rad,
                visibility_range,
                history,
            } => {
                buf.push(TAG_ENTER_CAST);
                buf.extend_from_slice(&cast_id.0.to_le_bytes());
                buf.extend_from_slice(&dim_id.0.to_le_bytes());
                buf.extend_from_slice(&spell_id.0.to_le_bytes());
                buf.extend_from_slice(&t_origin.to_le_bytes());
                write_vec3(&mut buf, *origin);
                buf.extend_from_slice(&yaw_rad.to_le_bytes());
                buf.extend_from_slice(&pitch_rad.to_le_bytes());
                buf.extend_from_slice(&visibility_range.to_le_bytes());
                buf.extend_from_slice(&(history.len() as u32).to_le_bytes());
                for op in history {
                    encode_control_op(&mut buf, op);
                }
            }
            Self::LeaveCast { cast_id } => {
                buf.push(TAG_LEAVE_CAST);
                buf.extend_from_slice(&cast_id.0.to_le_bytes());
            }
            Self::CastControl { cast_id, op } => {
                buf.push(TAG_CAST_CONTROL);
                buf.extend_from_slice(&cast_id.0.to_le_bytes());
                encode_control_op(&mut buf, op);
            }
            Self::RegisterSpell {
                spell_id,
                kir_bytes,
                dmk_source,
                bindings,
            } => {
                buf.push(TAG_REGISTER_SPELL);
                buf.extend_from_slice(&spell_id.0.to_le_bytes());
                buf.extend_from_slice(&(kir_bytes.len() as u32).to_le_bytes());
                buf.extend_from_slice(kir_bytes);
                match dmk_source {
                    Some(src) => {
                        let bytes = src.as_bytes();
                        buf.push(1);
                        buf.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                        buf.extend_from_slice(bytes);
                    }
                    None => buf.push(0),
                }
                buf.extend_from_slice(&(bindings.len() as u32).to_le_bytes());
                for (kind_tag, sym, val) in bindings {
                    buf.push(*kind_tag);
                    let sym_bytes = sym.as_bytes();
                    let sym_len = sym_bytes.len().min(u16::MAX as usize) as u16;
                    buf.extend_from_slice(&sym_len.to_le_bytes());
                    buf.extend_from_slice(&sym_bytes[..sym_len as usize]);
                    buf.extend_from_slice(&val.to_le_bytes());
                }
            }
        }
        buf
    }

    /// Decodes a compact little-endian binary payload into a [`SyncPacket`].
    pub fn decode(bytes: &[u8]) -> Result<Self, BridgeError> {
        let mut cursor = ByteCursor::new(bytes);
        let tag = cursor.read_u8()?;
        let packet = match tag {
            TAG_CLOCK_SYNC => Self::ClockSync {
                dim_id: DimensionId(cursor.read_u32()?),
                server_tick: cursor.read_u64()?,
                server_time: cursor.read_f64()?,
            },
            TAG_ENTER_CAST => {
                let cast_id = CastId(cursor.read_u64()?);
                let dim_id = DimensionId(cursor.read_u32()?);
                let spell_id = SpellId(cursor.read_u32()?);
                let t_origin = cursor.read_f64()?;
                let origin = cursor.read_vec3()?;
                let yaw_rad = cursor.read_f32()?;
                let pitch_rad = cursor.read_f32()?;
                let visibility_range = cursor.read_f32()?;
                let history_len = cursor.read_u32()? as usize;
                let mut history = Vec::with_capacity(history_len.min(1024));
                for _ in 0..history_len {
                    history.push(decode_control_op(&mut cursor)?);
                }
                Self::EnterCast {
                    cast_id,
                    dim_id,
                    spell_id,
                    t_origin,
                    origin,
                    yaw_rad,
                    pitch_rad,
                    visibility_range,
                    history,
                }
            }
            TAG_LEAVE_CAST => Self::LeaveCast {
                cast_id: CastId(cursor.read_u64()?),
            },
            TAG_CAST_CONTROL => Self::CastControl {
                cast_id: CastId(cursor.read_u64()?),
                op: decode_control_op(&mut cursor)?,
            },
            TAG_REGISTER_SPELL => {
                let spell_id = SpellId(cursor.read_u32()?);
                let kir_len = cursor.read_u32()? as usize;
                let kir_bytes = cursor.read_bytes(kir_len)?;
                let dmk_source = match cursor.read_u8()? {
                    0 => None,
                    1 => {
                        let dmk_len = cursor.read_u32()? as usize;
                        Some(cursor.read_utf8(dmk_len)?)
                    }
                    _ => {
                        return Err(BridgeError::InvalidPacket {
                            reason: "invalid RegisterSpell dmk_source flag",
                        });
                    }
                };
                let binding_count = cursor.read_u32()? as usize;
                let mut bindings = Vec::with_capacity(binding_count.min(256));
                for _ in 0..binding_count {
                    let kind_tag = cursor.read_u8()?;
                    let sym_len = cursor.read_u16()? as usize;
                    let sym = cursor.read_utf8(sym_len)?;
                    let val = cursor.read_f64()?;
                    bindings.push((kind_tag, sym, val));
                }
                Self::RegisterSpell {
                    spell_id,
                    kir_bytes,
                    dmk_source,
                    bindings,
                }
            }
            _ => {
                return Err(BridgeError::InvalidPacket {
                    reason: "unknown packet tag",
                });
            }
        };
        if !cursor.is_empty() {
            return Err(BridgeError::InvalidPacket {
                reason: "trailing unread bytes",
            });
        }
        Ok(packet)
    }
}

fn write_vec3(buf: &mut Vec<u8>, v: Vec3) {
    buf.extend_from_slice(&v.x.to_le_bytes());
    buf.extend_from_slice(&v.y.to_le_bytes());
    buf.extend_from_slice(&v.z.to_le_bytes());
}

fn encode_control_op(buf: &mut Vec<u8>, op: &CastControlOp) {
    match op {
        CastControlOp::CancelCast { t_kill } => {
            buf.push(OP_CANCEL_CAST);
            buf.extend_from_slice(&t_kill.to_le_bytes());
        }
        CastControlOp::ClearVolume {
            center,
            radius,
            t_kill,
            mask,
        } => {
            buf.push(OP_CLEAR_VOLUME);
            write_vec3(buf, *center);
            buf.extend_from_slice(&radius.to_le_bytes());
            buf.extend_from_slice(&t_kill.to_le_bytes());
            buf.extend_from_slice(&mask.to_le_bytes());
        }
        CastControlOp::KillUnitsBatch {
            t_kill,
            local_unit_ids,
        } => {
            buf.push(OP_KILL_UNITS_BATCH);
            buf.extend_from_slice(&t_kill.to_le_bytes());
            buf.extend_from_slice(&(local_unit_ids.len() as u32).to_le_bytes());
            for &id in local_unit_ids {
                buf.extend_from_slice(&id.to_le_bytes());
            }
        }
        CastControlOp::AnchorUpdate {
            anchor_id,
            t_sample,
            position,
            velocity,
            orientation,
        } => {
            buf.push(OP_ANCHOR_UPDATE);
            buf.extend_from_slice(&anchor_id.to_le_bytes());
            buf.extend_from_slice(&t_sample.to_le_bytes());
            write_vec3(buf, *position);
            write_vec3(buf, *velocity);
            match orientation {
                Some([yaw, pitch]) => {
                    buf.push(1);
                    buf.extend_from_slice(&yaw.to_le_bytes());
                    buf.extend_from_slice(&pitch.to_le_bytes());
                }
                None => buf.push(0),
            }
        }
        CastControlOp::UnitTransition {
            unit_id,
            t_split,
            trajectory,
            color_rgba,
            emissive,
        } => {
            buf.push(OP_UNIT_TRANSITION);
            buf.extend_from_slice(&unit_id.to_le_bytes());
            buf.extend_from_slice(&t_split.to_le_bytes());
            encode_trajectory(buf, trajectory);
            for c in color_rgba {
                buf.extend_from_slice(&c.to_le_bytes());
            }
            buf.extend_from_slice(&emissive.to_le_bytes());
        }
        CastControlOp::EntitySnapshotsBatch {
            t_sample,
            snapshots,
        } => {
            buf.push(OP_ENTITY_SNAPSHOTS_BATCH);
            buf.extend_from_slice(&t_sample.to_le_bytes());
            buf.extend_from_slice(&(snapshots.len() as u32).to_le_bytes());
            for snap in snapshots {
                buf.extend_from_slice(&snap.id.to_le_bytes());
                let tag_bytes = snap.tag.as_bytes();
                let tag_len = tag_bytes.len().min(u16::MAX as usize) as u16;
                buf.extend_from_slice(&tag_len.to_le_bytes());
                buf.extend_from_slice(&tag_bytes[..tag_len as usize]);
                write_vec3_f32(buf, snap.position);
                write_vec3_f32(buf, snap.velocity);
            }
        }
        CastControlOp::UnitTransitionsBatch { t_base, items } => {
            buf.push(OP_UNIT_TRANSITIONS_BATCH);
            buf.extend_from_slice(&t_base.to_le_bytes());
            buf.extend_from_slice(&(items.len() as u32).to_le_bytes());
            for item in items {
                buf.extend_from_slice(&item.unit_id.to_le_bytes());
                buf.extend_from_slice(&item.dt_offset.to_le_bytes());
                let is_linear = matches!(item.trajectory, TrajectoryPrimitive::Linear { .. });
                let mut flags = 0u8;
                if item.color_rgba.is_some() {
                    flags |= 1;
                }
                if item.emissive.is_some() {
                    flags |= 2;
                }
                if is_linear {
                    flags |= 4;
                }
                buf.push(flags);
                if let TrajectoryPrimitive::Linear { origin, velocity } = item.trajectory {
                    write_vec3_f32(buf, origin);
                    write_vec3_f32(buf, velocity);
                } else {
                    encode_trajectory(buf, &item.trajectory);
                }
                if let Some(rgba) = item.color_rgba {
                    for c in rgba {
                        buf.extend_from_slice(&c.to_le_bytes());
                    }
                }
                if let Some(em) = item.emissive {
                    buf.extend_from_slice(&em.to_le_bytes());
                }
            }
        }
    }
}

fn write_vec3_f32(buf: &mut Vec<u8>, v: Vec3) {
    buf.extend_from_slice(&(v.x as f32).to_le_bytes());
    buf.extend_from_slice(&(v.y as f32).to_le_bytes());
    buf.extend_from_slice(&(v.z as f32).to_le_bytes());
}

fn encode_trajectory(buf: &mut Vec<u8>, traj: &TrajectoryPrimitive) {
    match traj {
        TrajectoryPrimitive::Static { origin } => {
            buf.push(TRAJ_STATIC);
            write_vec3(buf, *origin);
        }
        TrajectoryPrimitive::Linear { origin, velocity } => {
            buf.push(TRAJ_LINEAR);
            write_vec3(buf, *origin);
            write_vec3(buf, *velocity);
        }
        TrajectoryPrimitive::ConstantAcceleration {
            origin,
            velocity,
            acceleration,
        } => {
            buf.push(TRAJ_CONST_ACCEL);
            write_vec3(buf, *origin);
            write_vec3(buf, *velocity);
            write_vec3(buf, *acceleration);
        }
        TrajectoryPrimitive::CircularArc {
            center,
            radius,
            initial_angle,
            angular_velocity,
            axial_velocity,
        } => {
            buf.push(TRAJ_CIRCULAR_ARC);
            write_vec3(buf, *center);
            buf.extend_from_slice(&radius.to_le_bytes());
            buf.extend_from_slice(&initial_angle.to_le_bytes());
            buf.extend_from_slice(&angular_velocity.to_le_bytes());
            buf.extend_from_slice(&axial_velocity.to_le_bytes());
        }
        TrajectoryPrimitive::CubicHermite {
            p0,
            v0,
            p1,
            v1,
            duration,
        } => {
            buf.push(TRAJ_CUBIC_HERMITE);
            write_vec3(buf, *p0);
            write_vec3(buf, *v0);
            write_vec3(buf, *p1);
            write_vec3(buf, *v1);
            buf.extend_from_slice(&duration.to_le_bytes());
        }
    }
}

fn decode_trajectory(cursor: &mut ByteCursor<'_>) -> Result<TrajectoryPrimitive, BridgeError> {
    match cursor.read_u8()? {
        TRAJ_STATIC => Ok(TrajectoryPrimitive::Static {
            origin: cursor.read_vec3()?,
        }),
        TRAJ_LINEAR => Ok(TrajectoryPrimitive::Linear {
            origin: cursor.read_vec3()?,
            velocity: cursor.read_vec3()?,
        }),
        TRAJ_CONST_ACCEL => Ok(TrajectoryPrimitive::ConstantAcceleration {
            origin: cursor.read_vec3()?,
            velocity: cursor.read_vec3()?,
            acceleration: cursor.read_vec3()?,
        }),
        TRAJ_CIRCULAR_ARC => Ok(TrajectoryPrimitive::CircularArc {
            center: cursor.read_vec3()?,
            radius: cursor.read_f64()?,
            initial_angle: cursor.read_f64()?,
            angular_velocity: cursor.read_f64()?,
            axial_velocity: cursor.read_f64()?,
        }),
        TRAJ_CUBIC_HERMITE => Ok(TrajectoryPrimitive::CubicHermite {
            p0: cursor.read_vec3()?,
            v0: cursor.read_vec3()?,
            p1: cursor.read_vec3()?,
            v1: cursor.read_vec3()?,
            duration: cursor.read_f64()?,
        }),
        _ => Err(BridgeError::InvalidPacket {
            reason: "unknown trajectory tag",
        }),
    }
}

fn decode_control_op(cursor: &mut ByteCursor<'_>) -> Result<CastControlOp, BridgeError> {
    match cursor.read_u8()? {
        OP_CANCEL_CAST => Ok(CastControlOp::CancelCast {
            t_kill: cursor.read_f64()?,
        }),
        OP_CLEAR_VOLUME => Ok(CastControlOp::ClearVolume {
            center: cursor.read_vec3()?,
            radius: cursor.read_f64()?,
            t_kill: cursor.read_f64()?,
            mask: cursor.read_u32()?,
        }),
        OP_KILL_UNITS_BATCH => {
            let t_kill = cursor.read_f64()?;
            let count = cursor.read_u32()? as usize;
            let mut local_unit_ids = Vec::with_capacity(count.min(4096));
            for _ in 0..count {
                local_unit_ids.push(cursor.read_u32()?);
            }
            Ok(CastControlOp::KillUnitsBatch {
                t_kill,
                local_unit_ids,
            })
        }
        OP_ANCHOR_UPDATE => {
            let anchor_id = cursor.read_u32()?;
            let t_sample = cursor.read_f64()?;
            let position = cursor.read_vec3()?;
            let velocity = cursor.read_vec3()?;
            let orientation = match cursor.read_u8()? {
                0 => None,
                1 => Some([cursor.read_f32()?, cursor.read_f32()?]),
                _ => {
                    return Err(BridgeError::InvalidPacket {
                        reason: "invalid AnchorUpdate orientation flag",
                    });
                }
            };
            Ok(CastControlOp::AnchorUpdate {
                anchor_id,
                t_sample,
                position,
                velocity,
                orientation,
            })
        }
        OP_UNIT_TRANSITION => {
            let unit_id = cursor.read_u32()?;
            let t_split = cursor.read_f64()?;
            let trajectory = decode_trajectory(cursor)?;
            let color_rgba = [
                cursor.read_f32()?,
                cursor.read_f32()?,
                cursor.read_f32()?,
                cursor.read_f32()?,
            ];
            let emissive = cursor.read_f32()?;
            Ok(CastControlOp::UnitTransition {
                unit_id,
                t_split,
                trajectory,
                color_rgba,
                emissive,
            })
        }
        OP_ENTITY_SNAPSHOTS_BATCH => {
            let t_sample = cursor.read_f64()?;
            let count = cursor.read_u32()? as usize;
            let mut snapshots = Vec::with_capacity(count.min(256));
            for _ in 0..count {
                let id = cursor.read_u64()?;
                let tag_len = cursor.read_u16()? as usize;
                let tag = cursor.read_utf8(tag_len)?;
                let position = cursor.read_vec3_f32()?;
                let velocity = cursor.read_vec3_f32()?;
                snapshots.push(WireEntitySnapshot {
                    id,
                    tag,
                    position,
                    velocity,
                });
            }
            Ok(CastControlOp::EntitySnapshotsBatch {
                t_sample,
                snapshots,
            })
        }
        OP_UNIT_TRANSITIONS_BATCH => {
            let t_base = cursor.read_f64()?;
            let count = cursor.read_u32()? as usize;
            let mut items = Vec::with_capacity(count.min(4096));
            for _ in 0..count {
                let unit_id = cursor.read_u32()?;
                let dt_offset = cursor.read_f32()?;
                let flags = cursor.read_u8()?;
                let trajectory = if (flags & 4) != 0 {
                    TrajectoryPrimitive::Linear {
                        origin: cursor.read_vec3_f32()?,
                        velocity: cursor.read_vec3_f32()?,
                    }
                } else {
                    decode_trajectory(cursor)?
                };
                let color_rgba = if (flags & 1) != 0 {
                    Some([
                        cursor.read_f32()?,
                        cursor.read_f32()?,
                        cursor.read_f32()?,
                        cursor.read_f32()?,
                    ])
                } else {
                    None
                };
                let emissive = if (flags & 2) != 0 {
                    Some(cursor.read_f32()?)
                } else {
                    None
                };
                items.push(CompactTransition {
                    unit_id,
                    dt_offset,
                    trajectory,
                    color_rgba,
                    emissive,
                });
            }
            Ok(CastControlOp::UnitTransitionsBatch { t_base, items })
        }
        _ => Err(BridgeError::InvalidPacket {
            reason: "unknown cast control op",
        }),
    }
}

struct ByteCursor<'a> {
    rest: &'a [u8],
}

impl<'a> ByteCursor<'a> {
    const fn new(rest: &'a [u8]) -> Self {
        Self { rest }
    }

    const fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], BridgeError> {
        if self.rest.len() < N {
            return Err(BridgeError::InvalidPacket {
                reason: "unexpected end of packet",
            });
        }
        let (head, tail) = self.rest.split_at(N);
        self.rest = tail;
        let mut out = [0u8; N];
        out.copy_from_slice(head);
        Ok(out)
    }

    fn read_u8(&mut self) -> Result<u8, BridgeError> {
        Ok(self.take::<1>()?[0])
    }

    fn read_u16(&mut self) -> Result<u16, BridgeError> {
        Ok(u16::from_le_bytes(self.take::<2>()?))
    }

    fn read_bytes(&mut self, len: usize) -> Result<Vec<u8>, BridgeError> {
        if self.rest.len() < len {
            return Err(BridgeError::InvalidPacket {
                reason: "unexpected end of packet in bytes",
            });
        }
        let (head, tail) = self.rest.split_at(len);
        self.rest = tail;
        Ok(head.to_vec())
    }

    fn read_utf8(&mut self, len: usize) -> Result<String, BridgeError> {
        if self.rest.len() < len {
            return Err(BridgeError::InvalidPacket {
                reason: "unexpected end of packet in utf8",
            });
        }
        let (head, tail) = self.rest.split_at(len);
        self.rest = tail;
        String::from_utf8(head.to_vec()).map_err(|_| BridgeError::InvalidPacket {
            reason: "invalid utf8 in packet",
        })
    }

    fn read_vec3_f32(&mut self) -> Result<Vec3, BridgeError> {
        Ok(Vec3::new(
            f64::from(self.read_f32()?),
            f64::from(self.read_f32()?),
            f64::from(self.read_f32()?),
        ))
    }

    fn read_u32(&mut self) -> Result<u32, BridgeError> {
        Ok(u32::from_le_bytes(self.take::<4>()?))
    }

    fn read_u64(&mut self) -> Result<u64, BridgeError> {
        Ok(u64::from_le_bytes(self.take::<8>()?))
    }

    fn read_f32(&mut self) -> Result<f32, BridgeError> {
        Ok(f32::from_le_bytes(self.take::<4>()?))
    }

    fn read_f64(&mut self) -> Result<f64, BridgeError> {
        Ok(f64::from_le_bytes(self.take::<8>()?))
    }

    fn read_vec3(&mut self) -> Result<Vec3, BridgeError> {
        Ok(Vec3::new(self.read_f64()?, self.read_f64()?, self.read_f64()?))
    }
}
