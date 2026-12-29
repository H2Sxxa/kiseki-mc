# Kiseki MC

English | [简体中文](README.zh.md)

3D analytical danmaku library and data-driven spellcard engine for **Minecraft 26.4+** (**NeoForge & Fabric** universal JAR), powered by the Rust [Kiseki](https://github.com/H2Sxxa/kiseki) continuous-time trajectory kernel and compiled to JVM bytecode with [Mocha](https://github.com/H2Sxxa/mocha).

Instead of spawning Minecraft `Entity` objects and integrating positions per tick, Kiseki MC compiles declarative `.dmk` patterns into immutable closed-form trajectories evaluated on demand, renders bullets via RenderPearl hardware instancing, and runs continuous-time SDF collision on the server.

---

## Design Overview

| Subsystem | Implementation |
| :--- | :--- |
| **Motion** | Immutable closed-form `f64` trajectories evaluated in `O(1)` in Rust; frame-rate independent on the client and synchronized with game pause / `/tick freeze` |
| **Rendering** | RenderPearl hardware instancing with 19 built-in 3D shapes & beams in static vertex buffers (`48 B/instance`), 3-pass shaders (Core, Shell, Additive Bloom), custom textured carriers (`*.png`, `*.quad.png`, `*.sphere.png`, `*.obj`), and distant billboard LOD |
| **Collision** | Server-side continuous-time swept SDF queries (spheres and 3D capsule beams), Rayon parallel evaluation, voxel terrain sync & reflection (`on wall_hit: reflect`), ally pass-through (`Entity.isAlliedTo`), and per-unit player graze tracking |
| **Networking** | Dimension-scoped `kiseki:sync` (`CustomPacketPayload`); server-loaded `.kir` patterns, resolved bindings (`RegisterSpell`), and casts (`EnterCast`) are batched and synced automatically—remote clients do not need server data packs installed |
| **Authoring** | Declarative `.dmk` DSL with math builtins, compile-time lists (`...` spread, `list.*`), relative shared modules (`use ... from "../lib/..."` via `data/<ns>/kiseki/lib/`), `hsv()`, `spin`, 10 spawn patterns, parameterized `shot` & inline overrides, composable `behavior` (`+` / `with`), laser `envelope`, triggers (`on time`, `on expire`, `on every`, `homing`, `on wall_hit`), and `/kiseki reload` / `/kiseki watch` hot-reload |

---

## Capabilities

- **19 Built-in 3D Meshes & Beams**: `orb`, `orb_glow`, `star_5`, `diamond`, `energy_ring`, `sparkle_4`, `beam_rainbow`, `beam_laser`, `beam_solid`, `rice`, `amulet`, `butterfly`, `heart`, `crescent`, `knife`, `arrow`, `scale`, `kunai`, `oval`. Directional meshes align to their 3D flight tangent and support per-shot `spin`.
- **File-as-Asset Resource Packs**: Drop custom assets into `assets/<namespace>/kiseki/assets/` and reference their stem via `extern { asset { <name> } }`:
  - `<name>.png` — camera-facing textured billboard sprite
  - `<name>.quad.png` — 3D world-oriented plane (e.g. spinning magic circles, seals)
  - `<name>.sphere.png` — 3D UV-mapped textured sphere (e.g. planets, fake moon)
  - `<name>.obj` (with optional `<name>.png`) — custom Wavefront 3D mesh
- **Built-in Entity Tags & Combat Policies**: Automatic sampling for `caster`, `target` (nearest non-ally living entity), `ally` (`Entity.isAlliedTo(caster)`), `living`, `player`, and `hostile`, plus per-shot `hit: despawn | pierce | none`.
- **Universal NeoForge + Fabric 26.4+ JAR**: Packages both `META-INF/neoforge.mods.toml` and `fabric.mod.json` in a single JAR sharing the same Rust kernel, shaders, and native library. Fabric requires **Fabric API**.
- **Multi-Dimension & Dedicated Server**: Each `ServerLevel` maintains an isolated simulation, voxel terrain snapshot, and `kiseki:sync` broadcast queue. Client rendering is isolated under `Dist.CLIENT` / `ClientModInitializer`.
- **Loader-Agnostic Java API (`dev.kiseki.api.*`)**: Register patterns, bind custom tags/assets/anchors/parameters, and subscribe to gameplay events using standard Java lambdas—emitted with full JVM `MethodParameters` and generic `Signature` metadata (`Consumer<KisekiBulletHitEvent>`, `Predicate<Entity>`) for seamless IDE autocompletion across NeoForge and Fabric.

---

## Visual Authoring & Example Packs

- **[Kiseki Studio](https://github.com/H2Sxxa/kiseki)** ([Releases](https://github.com/H2Sxxa/kiseki/releases)): Standalone desktop & web 3D editor with live `wgpu` viewport, timeline scrubbing, `@texture` preview, `.dmk` LSP diagnostics/completions, and `.world` test scenes.
- **[Example Spellcard Packs](examples/packs/README.md)**: Ready-to-use Minecraft 26.4+ data packs and resource packs under `examples/packs/`:
  - `examples/packs/thkaguyamod/` — 36 Touhou spellcards + `magic_circle.quad.png` resource pack
  - `examples/packs/gensokyo_ontology/` — 11 Touhou spellcards + `fake_lunar.png` resource pack
- **Workflow**: Edit and preview `.dmk` files in Kiseki Studio → save under `data/<namespace>/kiseki/patterns/` → run `/reload` (or `/kiseki reload` / `/kiseki watch on`) in-game.

---

## In-Game Commands

Place `.dmk` patterns under `data/<namespace>/kiseki/patterns/<name>.dmk` (and optional shared library modules under `data/<namespace>/kiseki/lib/*.dmk`, imported via `use ... from "../lib/..."`) in your mod or data pack and run `/reload` (or `/kiseki reload`). All `/kiseki` commands require operator permissions (`gamemaster`).

| Command | Description |
| :--- | :--- |
| `/kiseki` | Show runtime overview (active casts, GPU segments, loaded patterns) |
| `/kiseki preview <pattern>` | Preview a registered `.dmk` pattern (e.g. `kiseki:demo`) along your look direction (visuals + triggers/reflections, no entity damage) |
| `/kiseki info [pattern]` | Show overview or inspect a pattern's `BindingManifest` (`asset`, `tag`, `anchor`, `param`, `material`, `///` docs) |
| `/kiseki reload` | Reload all `.dmk` patterns from loaded data packs (`data/<namespace>/kiseki/patterns/`) |
| `/kiseki watch [on \| off]` | Toggle OS file watching for live `.dmk` hot-reload |
| `/kiseki config [reload \| set <key> <value>]` | View, reload, or modify `kiseki-server.toml` / `kiseki-client.toml` |
| `/kiseki clear` | Clear active casts across all dimensions |

---

## Java API Overview

See **[docs/usage.md](docs/usage.md)** for the full `.dmk` syntax, custom binding (`bindAsset` / `bindParam` / `bindTag` / `bindAnchor`), and event reference.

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

// In Item.use() or mob AI (uses caster's level, eye position, look direction, and ally/self-hit exclusion):
FROST_BOLT.cast(player);
```

### 2. Global Event Listeners (`dev.kiseki.api.event.KisekiEvents`)

For cross-pattern logic (e.g. shields, graze tracking, protected zones), subscribe globally via `KisekiEvents`. Event objects expose typed `getLevel()`, `getCaster()`, `getTarget()`, `getPlayer()`, and `getPatternName()`:

```java
import dev.kiseki.api.event.KisekiEvents;

KisekiEvents.onSpellCast(ev -> { if (isSafeZone(ev.ox, ev.oy, ev.oz)) ev.setCancelled(true); });
KisekiEvents.onBulletHit(ev -> { if (ev.getTarget() == myBoss) ev.setDamage(ev.getDamage() * 0.5f); });
KisekiEvents.onGraze(ev -> awardGrazeScore(ev.getPlayer()));
KisekiEvents.onBulletWallHit(ev -> spawnWallSpark(ev.getLevel(), ev.hit_x, ev.hit_y, ev.hit_z));
KisekiEvents.onSpellEnd(ev -> onPatternFinished(ev.getPatternName(), ev.cast_id));
```

---

## Configuration

Split into two files generated automatically on first launch:

**`config/kiseki-server.toml`**
```toml
enabled = true
aoi_exit_hysteresis = 32.0
default_hit_damage = 2.0
player_hitbox_radius = 0.25
player_graze_radius = 0.90
friendly_fire = false
```

**`config/kiseki-client.toml`**
```toml
max_gpu_segments = 1000000
```

---

## Repository Structure

| Crate | Role |
| :--- | :--- |
| `crates/kiseki-mc-core` | Pure-Rust scheduler (`ServerScheduler`, `ClientScheduler`), dual-radius AOI, `SyncPacket` codec (`ClockSync`, `RegisterSpell`, `EnterCast`, `LeaveCast`, `CastControl`), PLL clock sync (no MC/Mocha dependencies) |
| `crates/kiseki-mc-api` | Loader-agnostic API bridge, static 3D mesh library and instance packer, File-as-Asset registry, split `kiseki-server.toml` / `kiseki-client.toml` config, OS file watcher |
| `bindings/mc-26-4-sys` | Vanilla MC 26.4, RenderPearl, Blaze3D, Brigadier, and JOML bindings (`bindings/mc-26-4.toml`), used by `src/common/` |
| `bindings/neoforge-26-4-sys` | NeoForge 26.4 loader bindings (`bindings/neoforge-26-4.toml`), used only by `src/loader/neoforge/` |
| `bindings/fabric-26-4-sys` | Fabric Loader and Fabric API 26.4 bindings (`bindings/fabric-26-4.toml`), used only by `src/loader/fabric/` |
| `mods/kiseki-mc-26-4` | Universal NeoForge + Fabric 26.4+ mod: shared `src/common/` (renderer, combat, voxel sync, resources, commands, payload, public API) and isolated `src/loader/{neoforge,fabric}/` entrypoints |
| `examples/packs` | Reference data packs & resource packs (`thkaguyamod`, `gensokyo_ontology`) demonstrating `.dmk` authoring and File-as-Asset textures |

---

## Building from Source

Requires Rust `1.85+` and sibling checkouts of [`kiseki`](https://github.com/H2Sxxa/kiseki) and [`mocha`](https://github.com/H2Sxxa/mocha):

```bash
# Run core scheduler and protocol tests
cargo test -p kiseki-mc-core

# Build universal NeoForge + Fabric 26.4+ JAR
cd mods/kiseki-mc-26-4
../../../mocha/target/release/mocha pack --release
```

> **Platform Note**: Release JARs bundle compiled Rust native libraries for `windows-x86_64`, `linux-x86_64`, `linux-aarch64`, `macos-aarch64`, and `macos-x86_64`.

## License

Licensed under **AGPL-3.0-or-later**.
