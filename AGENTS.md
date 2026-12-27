# kiseki-mc Agent Instructions

## 1. Multi-Version Architecture & Workspace Boundaries
- `kiseki-mc` is a **multi-version, multi-loader** (NeoForge + Fabric universal JAR per MC version) 3D analytical danmaku **library mod** built on `kiseki` and `mocha`.
- Strict acyclic layering separating version-agnostic code from per-version adapters:
  - `crates/kiseki-mc-core`: pure-Rust headless server/client scheduler, AOI/sync protocol, and render bridge. Zero JVM, MC-version, or loader dependencies.
  - `crates/kiseki-mc-api`: **cross-version, loader-agnostic** public Java API (`dev.kiseki.api.*`), FFM runtime (`dev.kiseki.internal.*`), `config/kiseki.toml`, and OS-native `notify` file watcher. All public Java contracts and events belong here so downstream mods target one stable API across MC versions.
  - `bindings/{mc,<loader>}-<ver>-sys`: auto-generated per-version JVM bindings produced by `mocha bindgen` from `bindings/*.toml`.
  - `mods/kiseki-mc-<ver>`: thin per-MC-version adapter (`src/common/` for that MC version's engine/render/CLI bridge; `src/loader/{neoforge,fabric}/` for thin loader entrypoints). Keep shared logic in `kiseki-mc-core` / `kiseki-mc-api`; never duplicate core logic across version crates.
- **Library boundary**: keep `kiseki-mc` focused on danmaku simulation, rendering, collision, sync, resource loading, and Java API. Do not bundle opinionated gameplay/UI (spell card banners, boss bars, portraits, BGM/SFX).

## 2. Bindings & Mocha Red Lines
- **Always generate bindings — never hand-write `#[mocha_bind]` for MC / loader / library classes**:
  - For any Minecraft, rendering backend (e.g. RenderPearl / Blaze3D / OpenGL), Brigadier, JOML, NeoForge, or Fabric class/method/field, add it to the target version's `bindings/mc-<ver>.toml` (or `bindings/<loader>-<ver>.toml`) and regenerate via:
    `mocha bindgen --manifest bindings/<name>.toml --input-root <path/to/libraries>`
  - Only allow minimal hand-written `#[mocha_bind]` for:
    1. Tiny JDK helpers (`java/lang/*`, `java/util/*`) — **always verify exact JVM descriptors with `javap` first**.
    2. Zero-method opaque handles in `kiseki-mc-api` referencing stable cross-version vanilla JVM names (`ServerLevel`, `Entity`, `LivingEntity`).
  - Static and instance fields use `#[field("NAME")]` (never `#[static_field]`).
- **Mocha bytecode rules**:
  - Bind external `#[mocha_bind]` call results with explicit local type annotations (`let x: Foo = ...;`).
  - Keep `if` expression branches to a single value expression (use `let mut x = ...; if cond { ... x = ...; }` for multi-statement branches).

## 3. Cross-Version Resource, CLI & Adapter Conventions
- **Config**: `config/` only contains `config/kiseki-server.toml` and `config/kiseki-client.toml` (never `config/kiseki/spells/`).
- **Data & Resource Packs**:
  - `.dmk` patterns live in `data/<namespace>/kiseki/patterns/*.dmk` (reloaded on server start, `/reload`, `/kiseki reload`, or OS-native `/kiseki watch`).
  - `.obj` meshes, `.png` textures, and shaders live in `assets/<namespace>/...` referenced via MC resource identifiers.
- **CLI contract**:
  - `/kiseki` commands are OP-gated developer tools (`preview`, `clear`, `info`, `reload`, `watch`, `config`).
  - `/kiseki preview` is strictly non-colliding (`collidable = false`) so CLI tools never bypass host mod gameplay.
- **Version isolation**: MC-version-specific mechanics (e.g., 26.4 RenderPearl reversed-Z, `ServerOnlyCustomSuggestion`, `PermissionCheck.Require`, or older-version GL/Brigadier APIs) stay strictly inside `mods/kiseki-mc-<ver>/` and must never leak into `kiseki-mc-core` or `kiseki-mc-api`.

## 4. Rust, Build & Verification Rules
- No `.unwrap()` / `.expect()` in production code; use typed contextual errors (`thiserror`). Never swallow `Result`.
- Follow DRY, YAGNI, and KISS. Write all code comments and docs in English, and keep user-facing docs factual and restrained.
- Leave zero new compiler warnings; never add `#[allow(...)]` to silence new warnings.
- Run targeted checks for changed crates (`cargo test -p kiseki-mc-core`, `cargo check -p kiseki-mc-api -p kiseki-mc-<ver>`).
- Pack a version's universal JAR with an isolated target dir on Windows to avoid `rust-analyzer` DLL locks:
  `CARGO_TARGET_DIR=target/pack mocha pack mods/kiseki-mc-<ver> --release -o target/kiseki-mc-<ver>-universal.jar`
- Always inspect newly added or modified JVM classes with `javap` (and `javap -c` when touching descriptors/fields) before deploying.
