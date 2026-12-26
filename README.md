# Kiseki MC

English | [简体中文](README.zh.md)

3D analytical danmaku library mod for Minecraft 26.4+ (NeoForge & Fabric), built on the Rust [Kiseki](https://github.com/H2Sxxa/kiseki) continuous-time trajectory kernel and compiled to JVM bytecode with [Mocha](https://github.com/H2Sxxa/mocha).

Instead of spawning Minecraft `Entity` objects and integrating positions per tick, Kiseki MC compiles declarative `.dmk` patterns into immutable closed-form trajectories evaluated on demand, renders bullets via RenderPearl hardware instancing, and runs continuous-time SDF collision on the server.

---

## Design Overview

| Subsystem | Implementation |
| :--- | :--- |
| **Motion** | Immutable closed-form `f64` trajectories evaluated in `O(1)` in Rust; frame-rate independent on the client and synchronized with game pause / `/tick freeze` |
| **Rendering** | RenderPearl hardware instancing with 10 built-in 3D meshes in static vertex buffers (`48 B/instance`), 3-pass shaders (Core, Shell, Additive Bloom), and distant billboard LOD |
| **Collision** | Server-side continuous-time swept SDF queries (spheres and 3D capsule beams), Rayon parallel evaluation, voxel terrain sync, and per-unit player graze tracking |
| **Networking** | Dimension-scoped `kiseki:sync` (`CustomPacketPayload`); casts are replicated via compact `EnterCast` packets (~50 bytes) with same-tick batching and deterministic client playback |
| **Authoring** | Declarative `.dmk` DSL with math builtins, `hsv()`, 10 spawn patterns (`point`, `ring`, `fan`, `spiral`, `sphere`, `line`, `polygon`, `star`, `helix`, `grid`), parameterized `shot`, `envelope` beams, and `/kiseki reload` hot-reload |

---

## Capabilities

- **Built-in 3D Meshes & Beams**: `orb`, `orb_glow`, `star_5`, `diamond`, `energy_ring`, `sparkle_4`, `beam_rainbow`, `beam_laser`, `beam_solid`, `rice`, `amulet`, `butterfly`, `heart`, `crescent`. Directional meshes align to their 3D velocity tangent.
- **Per-Shot Hit Policies (`hit: despawn | pierce | none`)**: Normal bullets despawn on entity or solid block impact, beams can pierce without despawning, and decorative effects can skip collision.
- **Universal NeoForge + Fabric 26.4 JAR**: Packages both `META-INF/neoforge.mods.toml` and `fabric.mod.json` in a single JAR sharing the same Rust kernel, shaders, and native libraries.
- **Multi-Dimension & Dedicated Server**: Each `ServerLevel` maintains an isolated simulation, voxel terrain snapshot, and `kiseki:sync` channel. Client rendering is isolated under `Dist.CLIENT` / `ClientModInitializer`.
- **Loader-Agnostic Java API (`dev.kiseki.api.*`)**: Register patterns, bind custom tags/assets/parameters, and subscribe to gameplay events using standard Java lambdas without depending on NeoForge or Fabric APIs.

---

## Visual Authoring with Kiseki Studio

For authoring and previewing `.dmk` patterns outside Minecraft, **[Kiseki Studio](https://github.com/H2Sxxa/kiseki)** provides a standalone desktop editor with a 3D `wgpu` viewport, timeline scrubbing, `.dmk` LSP diagnostics/completions, and `.world` test scenes.

- **Repository**: [https://github.com/H2Sxxa/kiseki](https://github.com/H2Sxxa/kiseki) (`studio/`)
- **Releases**: [https://github.com/H2Sxxa/kiseki/releases](https://github.com/H2Sxxa/kiseki/releases)
- **Workflow**: Edit and preview `.dmk` files in Kiseki Studio, save them to `data/<namespace>/kiseki/patterns/` in a mod or data pack, and run `/reload` (or `/kiseki reload`) in-game.

---

## In-Game Commands

Place `.dmk` files under `data/<namespace>/kiseki/patterns/<name>.dmk` in your mod or data pack and run `/reload` (or `/kiseki reload`).

| Command | Description |
| :--- | :--- |
| `/kiseki demo` | Cast the built-in demo pattern along your look direction |
| `/kiseki cast <name>` | Cast a registered `.dmk` pattern (e.g. `kiseki:demo`) along your look yaw and pitch |
| `/kiseki info <name>` | Print the pattern's `BindingManifest` (assets, tags, anchors, parameters, `///` docs) |
| `/kiseki reload` | Reload all `.dmk` patterns from loaded data packs (`data/<namespace>/kiseki/patterns/`) |
| `/kiseki list` | List registered pattern names and compiled instance counts |
| `/kiseki status` | Show active casts, GPU segment count, and world voxel epoch |
| `/kiseki clear` | Clear active casts across all dimensions |

---

## Java API Overview

See **[docs/usage.md](docs/usage.md)** for the full `.dmk` syntax, custom binding (`bindAsset`/`bindParam`/`bindTag`), and event reference.

### 1. Registering and Casting Patterns (`dev.kiseki.api.Kiseki`)

```java
import dev.kiseki.api.Kiseki;
import dev.kiseki.api.KisekiPattern;
import net.minecraft.world.effect.MobEffectInstance;
import net.minecraft.world.effect.MobEffects;

public static final KisekiPattern FROST_BOLT = Kiseki.pattern("mymod:frost_bolt", dmkSource)
    .damage(6.0f)
    .bindTag("undead", e -> e.getType().is(EntityTypeTags.UNDEAD))
    .onHit(ev -> {
        if (ev.getTarget() != null) {
            ev.getTarget().addEffect(new MobEffectInstance(MobEffects.SLOWNESS, 60, 1));
        }
    })
    .onWallHit(ev -> spawnWallSpark(ev.getLevel(), ev.hit_x, ev.hit_y, ev.hit_z))
    .register();

// In Item.use() or mob AI (uses caster's level, eye position, look direction, and self-hit exclusion):
FROST_BOLT.cast(player);
```

### 2. Global Event Listeners (`dev.kiseki.api.event.KisekiEvents`)

For cross-pattern logic (e.g., shields, graze tracking, protected zones), subscribe globally via `KisekiEvents`. Event objects expose typed `getLevel()`, `getCaster()`, `getTarget()`, `getPlayer()`, and `getPatternName()`:

```java
import dev.kiseki.api.event.KisekiEvents;

KisekiEvents.onSpellCast(ev -> { if (isSafeZone(ev.ox, ev.oy, ev.oz)) ev.setCancelled(true); });
KisekiEvents.onBulletHit(ev -> { if (ev.getTarget() == myBoss) ev.setDamage(ev.getDamage() * 0.5f); });
KisekiEvents.onGraze(ev -> awardGrazeScore(ev.getPlayer()));
KisekiEvents.onBulletWallHit(ev -> spawnWallSpark(ev.getLevel(), ev.hit_x, ev.hit_y, ev.hit_z));
KisekiEvents.onSpellEnd(ev -> onPatternFinished(ev.getPatternName(), ev.cast_id));
```

---

## Configuration (`config/kiseki.toml`)

Generated on first launch:

```toml
enabled = true
max_gpu_segments = 65536
default_hit_damage = 2.0
player_hitbox_radius = 0.25
player_graze_radius = 0.90
friendly_fire = false
```

---

## Repository Structure

| Crate | Role |
| :--- | :--- |
| `crates/kiseki-mc-core` | Pure-Rust scheduler (`ServerScheduler`, `ClientScheduler`), dual-radius AOI, `SyncPacket` codec, PLL clock sync (no MC/Mocha dependencies) |
| `crates/kiseki-mc-api` | Loader-agnostic API bridge, static 3D mesh library and instance packer, `.dmk` disk loader, `config/kiseki.toml` |
| `bindings/mc-26-4-sys` | Vanilla MC 26.4, RenderPearl, Blaze3D, Brigadier, and JOML bindings (`bindings/mc-26-4.toml`), used by `src/common/` |
| `bindings/neoforge-26-4-sys` | NeoForge 26.4 loader bindings (`bindings/neoforge-26-4.toml`), used only by `src/loader/neoforge/` |
| `bindings/fabric-26-4-sys` | Fabric Loader and Fabric API 26.4 bindings (`bindings/fabric-26-4.toml`), used only by `src/loader/fabric/` |
| `mods/kiseki-mc-26-4` | Universal NeoForge + Fabric 26.4 mod: shared `src/common/` (renderer, combat, voxel sync, commands, payload, public API) and isolated `src/loader/{neoforge,fabric}/` entrypoints |

---

## Building from Source

Requires Rust `1.85+` and sibling checkouts of [`kiseki`](https://github.com/H2Sxxa/kiseki) and [`mocha`](https://github.com/H2Sxxa/mocha):

```bash
# Run core scheduler and protocol tests
cargo test -p kiseki-mc-core

# Build universal NeoForge + Fabric 26.4 JAR
../mocha/target/release/mocha pack mods/kiseki-mc-26-4 --release
```

## License

Dual-licensed under **MIT** or **Apache-2.0**.
