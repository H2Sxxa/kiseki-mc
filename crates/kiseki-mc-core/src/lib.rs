//! Pure-Rust Minecraft SC danmaku scheduler, binary protocol, and render-extraction bridge.
//!
//! This crate has zero Minecraft or Mocha dependencies and strictly separates:
//! - [`ServerScheduler`]: headless computation, dual-radius AOI, lazy per-cast `SimulationWorld`.
//! - [`ClientScheduler`]: smooth PLL clock, zero-`SimulationWorld` Tier-B `GpuSegmentBatch::pack_from_kir`
//!   primary path, Tier-A fallback, and cast-level frustum culling.
//! - [`SyncPacket`]: loader-agnostic compact binary protocol passed through MC `CustomPacketPayload`.

pub mod client;
pub mod clock;
pub mod error;
pub mod protocol;
pub mod server;
pub mod spell;

pub use client::{ClientCast, ClientCastBackend, ClientRenderBudget, ClientScheduler, VisibleGpuCast};
pub use clock::{
    ClientClockSync, MC_TICK_DURATION_SECS, MC_TICKS_PER_SECOND, mc_tick_to_sim_time,
    mc_tick_window,
};
pub use error::BridgeError;
pub use kiseki_core::{
    AnalyticSolid, BindingKind, EntityContact, EntitySnapshot, EntityVolume, HostBindings, SimTime,
    Vec3, VoxelDelta,
};
pub use kiseki_dsl::MemoryModuleResolver;
pub use kiseki_ir::{BindingEntry, BindingManifest, HitPolicy};
pub use kiseki_render::{
    CameraSnapshot, ExportBatch, ExportInstanceAbi, GpuSegmentAbi, GpuSegmentBatch,
};
pub use protocol::{CastControlOp, CastId, DimensionId, PlayerId, SyncPacket};
pub use server::{
    CastEntityHit, CastSpec, CastWallHit, OutboundPacket, PlayerObserver, ServerConfig,
    ServerScheduler, SimEvent,
};
pub use spell::{ManifestCheckReport, SpellAsset, SpellId, SpellRegistry};

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_DMK: &str = r#"
        shot linear_orb {
            trajectory: linear(origin: (0.0, 0.5, 0.5), vel: (10.0, 0.0, 0.0))
            sdf: sphere(0.25)
            lifetime: 5.0
            color: rgb(255, 80, 120)
            emissive: 2.0
        }

        emitter single_beam {
            repeat 1 ring(radius: 0.0, phase: 0.0, group: 1, mask: 2): linear_orb
        }

        main {
            emit(single_beam, at: 0.0)
        }
    "#;

    #[test]
    fn end_to_end_sc_dual_radius_aoi_and_zero_simworld_client() -> Result<(), BridgeError> {
        let mut server = ServerScheduler::minecraft_standard()?;
        let mut client_fighter = ClientScheduler::minecraft_standard();
        let mut client_spectator = ClientScheduler::minecraft_standard();

        let spell_id = SpellId(1);
        server.spells_mut().register_dmk(spell_id, TEST_DMK)?;
        client_fighter.spells_mut().register_dmk(spell_id, TEST_DMK)?;
        client_spectator
            .spells_mut()
            .register_dmk(spell_id, TEST_DMK)?;

        let overworld = DimensionId(0);
        let cast_id = server.cast_spell(CastSpec {
            dim_id: overworld,
            spell_id,
            origin: Vec3::ZERO,
            yaw_rad: 0.0,
            pitch_rad: 0.0,
            visibility_range: 256.0,
            collidable: true,
            caster_entity_id: -1,
        })?;

        // Casting alone must NOT instantiate a server SimulationWorld.
        assert!(!server.cast_has_sim_world(overworld, cast_id));

        // 3 players:
        // - Player 1 (fighter): inside CastBounds at (3, 0.5, 0.5)
        // - Player 2 (spectator): outside CastBounds (150 blocks away), within visibility_range
        // - Player 3 (far away): 1000 blocks away, must receive nothing
        let observers = [
            PlayerObserver {
                player_id: PlayerId(1),
                position: Vec3::new(3.0, 0.5, 0.5),
                view_distance: 256.0,
            },
            PlayerObserver {
                player_id: PlayerId(2),
                position: Vec3::new(150.0, 20.0, 0.0),
                view_distance: 256.0,
            },
            PlayerObserver {
                player_id: PlayerId(3),
                position: Vec3::new(1000.0, 64.0, 1000.0),
                view_distance: 256.0,
            },
        ];

        let aoi_packets = server.sync_player_aoi(overworld, &observers)?;
        assert_eq!(aoi_packets.len(), 2);
        assert!(aoi_packets.iter().all(|p| p.player_id != PlayerId(3)));

        // Round-trip binary SyncPacket to both subscribed clients.
        for outbound in &aoi_packets {
            let wire = outbound.packet.encode();
            match outbound.player_id {
                PlayerId(1) => client_fighter.apply_packet_bytes(&wire)?,
                PlayerId(2) => client_spectator.apply_packet_bytes(&wire)?,
                _ => unreachable!("player 3 was not subscribed"),
            }
        }

        // Both clients unpacked directly to Tier-B GpuDriven with ZERO SimulationWorld.
        assert!(client_fighter.cast(cast_id).is_some_and(ClientCast::is_gpu_driven));
        assert!(client_spectator.cast(cast_id).is_some_and(ClientCast::is_gpu_driven));
        assert_eq!(client_spectator.gpu_segments_used(), 1);

        // Spectator standing outside CastBounds triggers ZERO server SimulationWorld instantiation.
        let spectator_vol = EntityVolume {
            entity_id: 2,
            tag_bits: 1,
            collision_group: 2,
            collision_mask: 1,
            position: Vec3::new(150.0, 20.0, 0.0),
            velocity: Vec3::ZERO,
            shape: AnalyticSolid::Sphere {
                center: Vec3::ZERO,
                radius: 0.5,
            },
        };
        let window = mc_tick_window(0, 10)?;
        let spec_hits = server.query_entity_hits(overworld, &[spectator_vol], window)?;
        assert!(spec_hits.is_empty());
        assert!(!server.cast_has_sim_world(overworld, cast_id));

        // Fighter inside CastBounds lazily instantiates server SimulationWorld and registers hit.
        let fighter_vol = EntityVolume {
            entity_id: 1,
            tag_bits: 1,
            collision_group: 2,
            collision_mask: 1,
            position: Vec3::new(3.0, 0.5, 0.5),
            velocity: Vec3::ZERO,
            shape: AnalyticSolid::Sphere {
                center: Vec3::ZERO,
                radius: 0.5,
            },
        };
        let hits = server.query_entity_hits(overworld, &[fighter_vol], window)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].cast_id, cast_id);
        assert!(server.cast_has_sim_world(overworld, cast_id));

        // Spectator moves beyond R_exit (256 + 32 = 288) -> receives LeaveCast and frees GPU slot.
        let moved_observers = [
            observers[0],
            PlayerObserver {
                player_id: PlayerId(2),
                position: Vec3::new(400.0, 20.0, 0.0),
                view_distance: 256.0,
            },
            observers[2],
        ];
        let leave_packets = server.sync_player_aoi(overworld, &moved_observers)?;
        assert_eq!(leave_packets.len(), 1);
        assert_eq!(leave_packets[0].player_id, PlayerId(2));
        client_spectator.apply_packet_bytes(&leave_packets[0].packet.encode())?;
        assert_eq!(client_spectator.subscribed_cast_count(), 0);
        assert_eq!(client_spectator.gpu_segments_used(), 0);

        Ok(())
    }

    #[test]
    fn server_triggers_reflect_and_anchor_sync_roundtrip() -> Result<(), BridgeError> {
        let mut server = ServerScheduler::minecraft_standard()?;
        let mut client = ClientScheduler::minecraft_standard();

        let dmk = r#"
            shot bouncy {
                trajectory: linear(10.0)
                sdf: sphere(0.25)
                lifetime: 4.0
                color: rgb(255, 200, 80)
                emissive: 2.0
            }
            behavior sharp_turn {
                on time(0.2) {
                    turn(yaw: 90.0)
                    speed(12.0)
                }
            }
            main {
                emit(bouncy with sharp_turn, at: 0.0)
            }
        "#;

        let spell_id = SpellId(42);
        server.spells_mut().register_dmk(spell_id, dmk)?;
        client.spells_mut().register_dmk(spell_id, dmk)?;

        let dim = DimensionId(0);
        let cast_id = server.cast_spell(CastSpec {
            dim_id: dim,
            spell_id,
            origin: Vec3::ZERO,
            yaw_rad: 0.0,
            pitch_rad: 0.0,
            visibility_range: 128.0,
            collidable: true,
            caster_entity_id: -1,
        })?;

        let enter_pkts = server.sync_player_aoi(
            dim,
            &[PlayerObserver {
                player_id: PlayerId(1),
                position: Vec3::ZERO,
                view_distance: 128.0,
            }],
        )?;
        assert_eq!(enter_pkts.len(), 1);
        client.apply_packet_bytes(&enter_pkts[0].packet.encode())?;
        assert!(!client.cast(cast_id).is_some_and(ClientCast::is_gpu_driven));

        // Advance past t = 0.2s: deterministic `on time(0.2)` emits ZERO transition packets
        // (client evaluates deterministic Timer triggers locally with 0 bytes overhead!).
        let window = mc_tick_window(0, 6)?;
        let trigger_pkts = server.step_triggers(dim, &[], window)?;
        assert!(
            trigger_pkts.is_empty(),
            "deterministic on time trigger should require 0 sync packets"
        );

        // Dynamic AnchorUpdate round-trips and expands client world_bounds to cover moved anchor!
        let moved_pos = Vec3::new(120.0, 40.0, -80.0);
        let anchor_pkt = server
            .update_anchor(dim, cast_id, 0, moved_pos, Vec3::new(0.5, 0.0, 0.0))?
            .expect("cast exists");
        client.apply_packet_bytes(&anchor_pkt.encode())?;
        let client_bounds = client
            .cast(cast_id)
            .and_then(|c| c.world_bounds)
            .expect("client cast has world_bounds");
        assert!(
            client_bounds.max().x >= moved_pos.x - 1.0,
            "AnchorUpdate must expand world_bounds to cover moved anchor"
        );

        // Verify compact UnitTransitionsBatch & EntitySnapshotsBatch binary round-trip.
        let batch_pkt = SyncPacket::CastControl {
            cast_id,
            op: CastControlOp::UnitTransitionsBatch {
                t_base: 0.5,
                items: vec![protocol::CompactTransition {
                    unit_id: 0,
                    dt_offset: -0.02,
                    trajectory: kiseki_ir::TrajectoryPrimitive::Linear {
                        origin: Vec3::new(1.0, 2.0, 3.0),
                        velocity: Vec3::new(-10.0, 0.0, 0.0),
                    },
                    color_rgba: None,
                    emissive: None,
                }],
            },
        };
        let encoded = batch_pkt.encode();
        assert!(encoded.len() <= 55, "compact batch should be <= 55B, got {}", encoded.len());
        client.apply_packet_bytes(&encoded)?;

        Ok(())
    }

    #[test]
    fn import_param_and_auto_seed_specialize_per_cast() -> Result<(), BridgeError> {
        let dmk = r#"
shot dart(r) {
    trajectory: linear(8.0 * r)
    sdf: sphere(0.2)
    lifetime: 2.0
    color: rgb(255, 180, 90)
}

main(seed = 0.0, rank = 1.0) {
    for i in 0..4 {
        let x = hash(i + seed * 31.0, 0) * 5.0
        emit(dart(rank), at: 0.0, origin: (x, 1.0, 0.0))
    }
}
"#;
        let mut reg = SpellRegistry::new();
        reg.register_dmk(SpellId(7), dmk)?;
        let asset = reg.get(SpellId(7))?;
        assert!(asset.has_params);

        let bindings = HostBindings::new().bind(BindingKind::Parameter, "rank", 2.0);
        assert!(asset.check_bindings(&bindings).is_ok());

        let kir_cast1 = asset.resolve_kir_for_cast(CastId(1), &bindings)?;
        let kir_cast2 = asset.resolve_kir_for_cast(CastId(2), &bindings)?;
        let kir_cast1_client = asset.resolve_kir_for_cast(CastId(1), &bindings)?;

        assert_eq!(kir_cast1.as_ref(), kir_cast1_client.as_ref());
        assert_ne!(kir_cast1.as_ref(), kir_cast2.as_ref());

        Ok(())
    }
}
