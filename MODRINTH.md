# Kiseki MC

**Kiseki MC** is a 3D analytical danmaku library and data-driven spellcard engine for **Minecraft 26.4+** (**NeoForge & Fabric**, packaged as a single universal JAR).

Instead of spawning thousands of Minecraft `Entity` objects and integrating positions per tick, Kiseki MC compiles declarative `.dmk` patterns into immutable closed-form trajectories evaluated on demand in Rust—powered by the [Kiseki](https://github.com/H2Sxxa/kiseki) continuous-time kernel and compiled to JVM bytecode with [Mocha](https://github.com/H2Sxxa/mocha).

---

## Key Features

- **Zero-Entity Analytical Motion**: Closed-form `f64` trajectories evaluated in `O(1)`—smooth, frame-rate independent client playback synchronized with game pause and `/tick freeze`.
- **Hardware-Instanced 3D Rendering**: Built on Minecraft 26.4's RenderPearl pipeline with 19 built-in 3D bullet & beam shapes (`orb`, `orb_glow`, `star_5`, `diamond`, `energy_ring`, `sparkle_4`, `beam_rainbow`, `beam_laser`, `beam_solid`, `rice`, `amulet`, `butterfly`, `heart`, `crescent`, `knife`, `arrow`, `scale`, `kunai`, `oval`), 3-pass glow shading, per-shot `spin`, and distant billboard LOD.
- **File-as-Asset Resource Packs**: Drop custom assets into `assets/<namespace>/kiseki/assets/` without writing Java code:
  - `*.png` — camera-facing textured billboard sprites
  - `*.quad.png` — 3D world-oriented planes (e.g. spinning magic circles, seals)
  - `*.sphere.png` — 3D UV-mapped textured spheres (e.g. planets, globes)
  - `*.obj` (with optional `*.png`) — custom Wavefront 3D meshes
- **Continuous-Time Server Collision**: Server-authoritative swept SDF hit detection, solid block terrain reflection (`on wall_hit: reflect`), homing & timed triggers, built-in entity tags (`caster`, `target`, `ally`, `living`, `player`, `hostile`), ally pass-through (`Entity.isAlliedTo`), and deduplicated player graze events.
- **Multiplayer Ready (Zero Client Data Packs)**: Place `.dmk` patterns under `data/<namespace>/kiseki/patterns/` (and optional shared library modules under `data/<namespace>/kiseki/lib/*.dmk` imported via `use ... from "../lib/..."`) on the server and run `/reload`. Compiled patterns and bindings are automatically synced to connected clients over the `kiseki:sync` channel—clients do **not** need server data packs installed, and optional resource packs gracefully fall back when absent.
- **Loader-Agnostic Java API (`dev.kiseki.api.*`)**: Fluent Java API with full JVM `MethodParameters` and generic `Signature` metadata (`Consumer<KisekiBulletHitEvent>`, `Predicate<Entity>`) for seamless IDE autocompletion across NeoForge and Fabric.

---

## Visual Authoring & Example Packs

- **Kiseki Studio**: Author and preview `.dmk` patterns outside Minecraft with the standalone 3D editor **[Kiseki Studio](https://github.com/H2Sxxa/kiseki/releases)** (live `wgpu` viewport, timeline scrubbing, `@texture` preview, and `.dmk` LSP).
- **Example Spellcard Packs**: Ready-to-use Touhou data packs & resource packs are available in [`examples/packs/`](https://github.com/H2Sxxa/kiseki-mc/tree/main/examples/packs) on GitHub (`thkaguyamod` with 36 spellcards + `gensokyo_ontology` with 11 spellcards).

---

## Commands

All `/kiseki` commands require operator permissions (`gamemaster`):

| Command | Description |
| :--- | :--- |
| `/kiseki` | Show runtime overview (active casts, GPU segments, loaded patterns) |
| `/kiseki preview <pattern>` | Preview a registered `.dmk` pattern (e.g. `kiseki:demo`) along your look direction (no entity damage) |
| `/kiseki info [pattern]` | Show overview or inspect a pattern's required bindings (`asset`, `tag`, `anchor`, `param`, `material`) |
| `/kiseki reload` | Reload all `.dmk` patterns from loaded data packs (`data/<namespace>/kiseki/patterns/`) |
| `/kiseki watch [on \| off]` | Toggle OS file watching for live `.dmk` hot-reload |
| `/kiseki config [reload \| set <key> <value>]` | View, reload, or update `kiseki-server.toml` / `kiseki-client.toml` |
| `/kiseki clear` | Clear active casts across all dimensions |

---

## Configuration

Split into two files generated automatically on first launch:
- `config/kiseki-server.toml` — master toggle, AOI hysteresis, default hit damage, player hitbox/graze radii, friendly fire.
- `config/kiseki-client.toml` — client GPU segment budget (`max_gpu_segments`).

---

> **Multi-Platform Native Support**: Prebuilt Rust natives for `windows-x86_64`, `linux-x86_64`, `linux-aarch64`, `macos-aarch64`, and `macos-x86_64` are bundled directly inside the universal JAR.
