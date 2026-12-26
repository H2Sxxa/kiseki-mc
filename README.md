# Kiseki MC

English | [简体中文](README.zh.md)

**Next-generation 3D analytical danmaku library mod for Minecraft 26.4+** — powered by the pure-Rust [Kiseki](https://github.com/H2Sxxa/kiseki) continuous-time danmaku kernel, [Mocha](https://github.com/H2Sxxa/mocha) zero-Java bytecode compilation, and Vulkan / RenderPearl hardware instancing.

Cast **tens of thousands of glowing 3D bullets, volumetric rainbow lasers, star sigils, and spherical fireworks** at 60–144+ FPS with **zero Minecraft `Entity` objects, zero JVM GC churn, O(1) multiplayer bandwidth, and live `.dmk` hot-reload**.

---

## Why Kiseki MC?

| Capability | Traditional Java Danmaku Mods | Kiseki MC |
| :--- | :--- | :--- |
| **Motion Kernel** | 20 TPS per-tick integration (`pos += vel * dt`) over Java heap objects | Immutable closed-form `f64` trajectories evaluated in `O(1)` in Rust; silky-smooth at 144/240 Hz and automatically frozen on ESC pause & `/tick freeze` |
| **Client Rendering** | Per-bullet CPU vertex building (`BufferBuilder`) | **Vulkan/RenderPearl hardware instancing**: 10 sculpted 3D meshes resident in static VRAM, `48 B/instance` upload, 3-pass Core + Fresnel Shell + Bloom shaders, automatic distant Billboard LOD |
| **Collision & Terrain** | Discrete 20 TPS AABB checks (fast bullets & lasers tunnel through targets/walls) | **Continuous-time swept SDF collision** (spheres + 3D capsule beams), Rayon multi-core parallel, lazy per-cast `SimulationWorld`, live voxel terrain sync, deduplicated player graze |
| **Multiplayer Sync** | Per-bullet spawn/update packets (hundreds of KB to MB bursts) | **O(1) ~50-byte `EnterCast`** over `kiseki:sync` (`CustomPacketPayload`); deterministic client reconstruction per dimension |
| **Spell Authoring** | Hardcoded Java `tick()` classes requiring full rebuilds | Declarative `.dmk` DSL with math builtins, `hsv()`, 10 3D patterns (`ring`, `fan`, `spiral`, `sphere`, `line`, `polygon`, `star`, `helix`, `grid`), `wave()` splines, `envelope` lasers, and **`/kiseki reload` hot-reload** |

---

## Features

- **10 Sculpted 3D Bullet Meshes + Volumetric Beams**: `orb`, `orb_glow`, `star_5`, `diamond`, `energy_ring`, `sparkle_4`, `beam_rainbow`, `beam_laser`, `beam_solid`, `rice`, `amulet`, `butterfly`, `heart`, `crescent` — directional bullets orient nose-first along their 3D velocity tangent.
- **Per-Shot Hit Policies (`hit: despawn | pierce | none`)**: Beams pierce cleanly without vanishing on first contact, decorative charge rings skip collision with zero CPU cost, and normal bullets despawn on entity or solid wall impact.
- **Universal NeoForge + Fabric 26.4 Single JAR**: Ships both `META-INF/neoforge.mods.toml` and `fabric.mod.json` inside one universal JAR sharing the exact same Rust kernel, 3D shaders, and 5-platform native libraries.
- **Full Multi-Dimension & Dedicated Server Support**: Every `ServerLevel` (Overworld, Nether, End, modded dimensions) runs its own isolated simulation, voxel terrain snapshot, and dimension-scoped `kiseki:sync` broadcast. Client rendering lives strictly under `Dist.CLIENT` / `ClientModInitializer`.
- **Loader-Agnostic Java Modder API (`dev.kiseki.api.*`)**: Cast spells and subscribe to all 5 gameplay events with plain Java lambdas — zero NeoForge/Fabric coupling required.

---

## Authoring `.dmk` Visually with Kiseki Studio

Don't write complex 3D danmaku blind — use **[Kiseki Studio](https://github.com/H2Sxxa/kiseki)** (our standalone desktop workbench with a live 3D `wgpu` viewport, timeline scrubbing, `.dmk` LSP completions & diagnostics, and `.world` arena testing):

- **Repository & Source**: [https://github.com/H2Sxxa/kiseki](https://github.com/H2Sxxa/kiseki) (`studio/`)
- **Downloads / Releases**: [https://github.com/H2Sxxa/kiseki/releases](https://github.com/H2Sxxa/kiseki/releases)
- **Workflow**: Design and scrub your `.dmk` pattern in Kiseki Studio -> save it into `config/kiseki/spells/` -> run `/kiseki reload` in-game for instant hot-reload!

---

## In-Game Commands

Drop any `.dmk` spell card into `config/kiseki/spells/` and run `/kiseki reload` — no restart required.

| Command | Description |
| :--- | :--- |
| `/kiseki demo` | Cast the built-in 3D showcase spell along your look direction |
| `/kiseki cast <name>` | Cast any registered `.dmk` spell oriented along your look yaw & pitch |
| `/kiseki info <name>` | Inspect the spell's `BindingManifest` (assets, tags, anchors, parameters, `///` docs) |
| `/kiseki reload` | Hot-reload all `.dmk` files from `config/kiseki/spells/` |
| `/kiseki list` | List all registered spell names and compiled instance counts |
| `/kiseki status` | Show active casts, GPU segments, and world voxel epoch |
| `/kiseki clear` | Clear all active casts across all dimensions |

---

## Java Modder Quick Start

> For the complete authoring, custom binding (`bindAsset`/`bindParam`/`bindTag`), and event reference, see **[docs/usage.md](docs/usage.md)**.

### 1. Define, Bind & Cast a Pattern (`dev.kiseki.api.Kiseki`)

Everything for a weapon, familiar, or boss attack lives in one fluent declaration:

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

// Inside Item.use() or Mob AI — automatically uses dimension, eye pos, yaw/pitch & caster exclusion:
FROST_BOLT.cast(player);
```

### 2. Global Event Bus (`dev.kiseki.api.event.KisekiEvents`)

For cross-cutting listeners (shields, graze scoreboards, anti-danmaku barriers), subscribe globally using standard `Consumer` lambdas — all events expose strongly-typed `getLevel()`, `getCaster()`, `getTarget()`, `getPlayer()`, and `getPatternName()`:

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

Generated automatically on first launch:

```toml
enabled = true
max_gpu_segments = 65536
default_hit_damage = 2.0
player_hitbox_radius = 0.25
player_graze_radius = 0.90
friendly_fire = false
```

---

## Architecture

| Crate | Role |
| :--- | :--- |
| `crates/kiseki-mc-core` | Pure-Rust MC scheduler (`ServerScheduler`, `ClientScheduler`), dual-radius AOI, `SyncPacket` binary codec, PLL clock sync, zero MC/Mocha deps |
| `crates/kiseki-mc-api` | Loader-agnostic public Java API (`KisekiApi`, `KisekiEvents`), static 3D mesh library & instanced frame packer, `.dmk` disk loader, `config/kiseki.toml` |
| `bindings/mc-26-4-sys` | Vanilla MC 26.4 + RenderPearl + Blaze3D + Brigadier + JOML bindings (`mocha bindgen --manifest bindings/mc-26-4.toml`), consumed by `src/common/` |
| `bindings/neoforge-26-4-sys` | NeoForge 26.4 + FML + Bus loader-only bindings (`bindings/neoforge-26-4.toml`), consumed only by `src/loader/neoforge/` |
| `bindings/fabric-26-4-sys` | Fabric Loader + Fabric API 26.4 loader-only bindings (`bindings/fabric-26-4.toml`), consumed only by `src/loader/fabric/` |
| `mods/kiseki-mc-26-4` | Universal NeoForge + Fabric 26.4 JAR: loader-agnostic `src/common/` (RenderPearl 3-pass renderer, combat, voxel sync, commands, payload) + isolated `src/loader/{neoforge,fabric}/` adapters |

---

## Building from Source

Requires Rust `1.85+` and sibling checkouts of [`kiseki`](https://github.com/H2Sxxa/kiseki) and [`mocha`](https://github.com/H2Sxxa/mocha):

```bash
# Run core scheduler & protocol tests
cargo test -p kiseki-mc-core

# Pack universal NeoForge + Fabric 26.4 JAR (includes native runtime + compiled JVM bytecode + shaders)
../mocha/target/release/mocha pack mods/kiseki-mc-26-4 --release
```

## License

Dual-licensed under **MIT** or **Apache-2.0**.
