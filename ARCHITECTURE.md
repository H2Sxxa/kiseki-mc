# kiseki-mc Architecture (MC 26.4+ · 1M SC Danmaku)

`kiseki-mc` bridges the pure-Rust **Kiseki** analytical 3D danmaku kernel into **Minecraft: Java Edition 26.4+** using **Mocha** (`mocha-jvm` + `mocha bindgen` + `mocha pack`).

## 1. Core Architectural Invariants

1. **Server Computes, Client Renders (Decoupled from `SimulationWorld`)**:
   - The scheduling, AOI, clock-sync, and protocol layers operate purely on lightweight metadata (`CastMeta`, `CastBounds`, `SyncPacket`) and never require a persistent `SimulationWorld`.
   - **Server (`ServerScheduler`)**: Headless (zero `kiseki-render`). Instantiates a per-Cast `SimulationWorld` **lazily** only when `collidable` is true and at least one player intersects `CastBounds`. Pure visual casts or unattended casts hold zero `SimulationWorld`.
   - **Client (`ClientScheduler`)**: Zero collision structures and zero spatial hashes. Uses `GpuSegmentBatch::pack_from_kir` to unpack `.kir` directly into 176-byte `GpuSegmentAbi` buffers with **zero persistent `SimulationWorld`** (falling back to a read-only `SimulationWorld` only for casts using dynamic `Anchor` or `color_cycle`).
2. **Per-Cast Lifecycle Isolation**:
   - Dimensions share a single read-only `VoxelEnvironmentSnapshot` (`16x16x16` chunk sections, batched once per tick so `world_epoch` increments at most once per tick).
   - Each spell cast has a unique `CastId` with its own isolated memory and GPU buffer slot. `(CastId, LocalUnitId)` is 100% deterministic across server and all clients regardless of join/subscription order, and `LeaveCast` / expiration reclaims all memory in `O(1)`.
3. **Dual-Radius AOI (Visual vs. Collision Relevancy)**:
   - `CastBounds`: Conservative world-space `Aabb3` computed in `O(spawns + ops)` via `KirProgram::estimated_spatial_bounds()`.
   - **Visual Relevancy** (hysteresis `R_exit = R_enter + hysteresis`): `distance(player, CastBounds) <= min(player_render_dist, cast.visibility_range)` determines `EnterCast` / `LeaveCast` subscriptions and targeted `CastControl` routing. Spectators outside `CastBounds` still see distant danmaku at low LOD with zero server collision cost.
   - **Collision Relevancy**: Only entities whose swept AABB intersects `CastBounds` trigger server-side `query_entity_contacts_direct` (parallel `rayon` scan, skipping `collision_group == 0 && collision_mask == 0` units with zero `SlidingSpatialHash` rebuild).
4. **Strict Server/Client Runtime Isolation**:
   - Single-player Integrated Server runs server and client threads concurrently in one JVM. `ServerScheduler` and `ClientScheduler` are strictly separate instances communicating solely via opaque `SyncPacket` byte buffers—zero shared mutable state or cross-thread lock contention.
5. **Library-First, Zero `#[cfg]` & Zero-MC CI**:
   - All shared logic lives in `crates/kiseki-mc-core` (zero MC / Mocha deps).
   - Curated, on-demand `mocha bindgen` bindings (`bindings/mc-26-4-neoforge-sys`) are committed to Git so CI builds and cross-platform `mocha pack` Fat JARs run with zero Minecraft downloads.

## 2. MC 26.4 RenderPearl Rendering Strategy

MC 26.4's `com.mojang.renderpearl.api` exposes `GpuBuffer`, `writeToBuffer`, `pushConstants`, `drawIndexed` (instanced), and `drawIndexedIndirect`, without a `ComputePass` API.

- **Tier-B (1M Primary, Zero Per-Frame Upload)**: Upload `GpuSegmentBatch` (`176 B/segment`) once on `EnterCast` (packed asynchronously off the render thread via `GpuSegmentBatch::pack_from_kir`). Each frame pushes only `(u_time, camera_pos, view_proj)` via `pushConstants`; the Vertex Shader evaluates closed-form trajectories and emits degenerate triangles for expired/culled/strided instances.
- **Tier-A (Fallback)**: For casts requiring dynamic `Anchor` or `color_cycle`, run `extract_export_batch_parallel` (`80 B/instance` `ExportInstanceAbi`) and upload via Panama FFM `critical(true)` zero-copy slices.
- **Overdraw & VRAM Budget**: Cast-level frustum cull via `CastBounds`, distance LOD clamping, deterministic `instance_id % stride == 0` thinning under load, and capped GPU buffer pool.

## 3. Binary Wire Protocol (`SyncPacket`)

All packets are encoded/decoded inside `kiseki-mc-core` and passed through MC `CustomPacketPayload` as opaque `byte[]`:

| Packet | Size | Direction | Purpose |
| :--- | :--- | :--- | :--- |
| `ClockSync` | 21 B | S -> C | Periodic (1 Hz) dimension clock calibration for client PLL |
| `EnterCast` | ~64–128 B + history | S -> C | Subscribe player to a `CastId` (also handles Late-Join with zero replay) |
| `LeaveCast` | 9 B | S -> C | Unsubscribe player; client drops cast memory & GPU slot immediately |
| `CastControl` | ~20–64 B | S -> C | Targeted sparse ops (`CancelCast`, `ClearVolume`, `KillUnitsBatch`, `AnchorUpdate`) |

## 4. Workspace Layout (Library Mod · Per-Loader Isolation)

```text
kiseki-mc/
├── ARCHITECTURE.md
├── Cargo.toml
├── bindings/
│   └── mc-26-4-neoforge-sys/      # Curated on-demand `mocha bindgen` crate (committed for CI)
├── crates/
│   ├── kiseki-mc-core/            # Pure Rust SC scheduler, protocol, clock, spell registry (0 MC, 0 Mocha)
│   └── kiseki-mc-api/             # Loader-agnostic public Java API (`dev.kiseki.api.*`) + shared config/version/FFM (`dev.kiseki.internal.*`)
└── mods/
    └── kiseki-mc-neoforge-26-4/   # Pure NeoForge 26.4+ runtime mod -> `kiseki-mc-neoforge-26.4.jar` (zero Fabric, zero `#[cfg]`)
    └── (kiseki-mc-fabric-26-4/)   # Future Fabric 26.4+ runtime mod sharing identical `dev.kiseki.api.*`
```
