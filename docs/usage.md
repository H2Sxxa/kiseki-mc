# Kiseki MC Developer & Authoring Guide

English | [简体中文](usage.zh.md)

This guide covers authoring `.dmk` patterns, binding custom assets, tags, and parameters, handling gameplay events, and casting patterns from items, mobs, or datapack/modpack configs.

> **Visual Editor**: **[Kiseki Studio](https://github.com/H2Sxxa/kiseki/releases)** (from [H2Sxxa/kiseki](https://github.com/H2Sxxa/kiseki)) provides a standalone 3D preview viewport, timeline scrubbing, and `.dmk` LSP completions for editing `.dmk` files before placing them in `data/<namespace>/kiseki/patterns/` or embedding them in a mod.

---

## 1. Quick Start (Item / Weapon Integration)

`dev.kiseki.api.Kiseki` groups a pattern's `.dmk` source, default damage, custom bindings, and pattern-scoped event callbacks into a single registration call:

```java
import dev.kiseki.api.Kiseki;
import dev.kiseki.api.KisekiPattern;
import net.minecraft.world.effect.MobEffectInstance;
import net.minecraft.world.effect.MobEffects;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.InteractionResult;
import net.minecraft.world.item.Item;
import net.minecraft.world.level.Level;

public final class FrostWandPatterns {
    private static final String FROST_BOLT_DMK = """
        extern {
            asset { star_5 }
        }

        let ICE_CYAN = hsv(195.0, 0.80, 1.0)

        shot frost_star(spd) {
            trajectory: linear(spd)
            sdf: sphere(0.22)
            lifetime: 2.5
            color: ICE_CYAN
            emissive: 2.4
            asset: star_5
        }

        emitter frost_fan {
            repeat 5 fan(spread: 36.0, radius: 0.6): alt(frost_star(16.0), frost_star(14.5))
        }

        @pose(look)
        main {
            emit(frost_fan, at: 0.0)
        }
        """;

    public static final KisekiPattern FROST_BOLT = Kiseki.pattern("mymod:frost_bolt", FROST_BOLT_DMK)
        .damage(6.0f)
        .onHit(ev -> {
            LivingEntity target = ev.getTarget();
            Entity caster = ev.getCaster();
            if (target != null) {
                target.addEffect(new MobEffectInstance(MobEffects.SLOWNESS, 60, 1));
            }
        })
        .onWallHit(ev -> {
            // Spawn particles, play a sound, or call ev.setDespawnBullet(false)
        })
        .register();
}
```

Cast from an `Item` or mob AI:

```java
public class FrostWandItem extends Item {
    @Override
    public InteractionResult use(Level level, Player player, InteractionHand hand) {
        if (!level.isClientSide()) {
            // Reads level, eye position, yaw/pitch, and excludes `player` from self-hit
            FrostWandPatterns.FROST_BOLT.cast(player);
        }
        return InteractionResult.SUCCESS;
    }
}
```

For block entities, traps, turrets, or explicit world coordinates:

```java
// Position only (for symmetric rings / spheres / traps):
long castId = FrostWandPatterns.FROST_BOLT.castAt(serverLevel, x, y, z);

// Position + aim direction (yaw/pitch in degrees):
long directedId = FrostWandPatterns.FROST_BOLT.castAt(serverLevel, x, y, z, yawDeg, pitchDeg);

// Full control with explicit caster entity ID (-1 if none):
long ownedId = FrostWandPatterns.FROST_BOLT.castAt(serverLevel, x, y, z, yawDeg, pitchDeg, casterEntityId);
```

---

## 2. Writing `.dmk` Patterns

Both single-shot projectiles and multi-phase boss attacks are authored as `.dmk` modules with a `main` entry block. Total duration is inferred from emitted shot start times and lifetimes.

### Single-Shot Pattern

```dmk
extern {
    asset { rice }
}

shot needle {
    trajectory: linear(24.0)
    sdf: sphere(0.14)
    lifetime: 1.4
    color: hsv(350.0, 0.85, 1.0)
    emissive: 2.5
    asset: rice
}

@pose(look)
main {
    emit(needle, at: 0.0)
}
```

### Multi-Phase Pattern (Parameterized Shots, Beams, and Composable Behaviors)

```dmk
extern {
    asset { beam_rainbow, energy_ring, star_5 }
    tag { living, caster }
}

let CYAN = hsv(190.0, 0.85, 1.0)
let BEAM_LEN = 40.0

shot main_beam {
    trajectory: static()
    sdf: beam(length: BEAM_LEN, radius: 1.75)   // capsule beam along +X
    lifetime: envelope(5.0, telegraph: 1.2, expand: 0.18, collapse: 0.35)
    color: rgb(255, 250, 240)
    emissive: 3.6
    asset: beam_rainbow
    hit: pierce                                 // pierces targets without despawning
}

shot shock_ring {
    trajectory: linear(18.0)
    sdf: ring(2.2)                              // ring SDF shorthand
    lifetime: 1.5
    color: CYAN
    asset: energy_ring
    hit: none                                   // visual only, skips collision
}

behavior sharp_turn {
    on time(0.8) {
        turn(yaw: 35.0, pitch: 5.0)             // analytical heading turn
        set_speed(14.0)
    }
}

shot star(hue, spd) {
    trajectory: linear(spd)
    sdf: sphere(0.28)
    lifetime: 3.0
    color: hsv(hue, 0.85, 1.0)
    asset: star_5
}

emitter star_volley {
    repeat 7 fan(spread: 60.0, radius: 1.0): alt(
        star(48.0, 10.0) with sharp_turn,
        star(190.0, 11.5) with sharp_turn,
        star(320.0, 9.5) with sharp_turn,
    )
}

@pose(look)
main {
    phase charge {
        emit(main_beam, at: 0.0)
    }
    phase blast {
        emit(shock_ring, at: 1.25, repeat: 6, every: 0.4)
        emit(star_volley, at: 1.3, repeat: 4, every: 0.6)
    }
}
```

### `.dmk` Language Summary
- **Typed `let` constants & lists**: scalars (`let SPD = lerp(8.0, 12.0, 0.5)`), colors (`let CYAN = hsv(190.0, 0.85, 1.0)`), 3D vectors (`(0.5, 0.0, 0.0)`), first-class `Sdf`/`Trajectory` values, and compile-time lists (`[a, b, ...spread]`, `list.rev` / `list.slice` / `list.range` / `list.fill` / `list.len`, `for item in list`).
- **Parameterized `shot` & inline overrides**: declare reusable `shot name(p1, p2) { ... }` templates and derive variants inline with `base_shot { color: ..., scale: ... }`.
- **Composable `behavior`**: separate dynamic triggers from static `shot` definitions, combine with `b1 + b2`, and attach with `shot_expr with b`.
- **Relative module imports**: share common constants, SDFs, shots, and behaviors across patterns via `use { a, b } from "../lib/common"` or `use * from "../lib/common"`.
- **SDF primitives**: `sphere(r)`, `beam(length: L, radius: R[, centered: true])`, `ring(r)`, `capsule((ax,ay,az), (bx,by,bz), radius: r)`.
- **Spawn patterns**: `point`, `ring`, `fan` (centered on `+X`), `sphere`, `spiral`, `line`, `polygon`, `star`, `helix`, `grid`.
- **Hit policies**: `hit: despawn` (default), `hit: pierce`, `hit: none`.
- **Cast pose**: place `@pose(look)` (default, full yaw+pitch), `@pose(horizontal)` (yaw only, pitch = 0), or `@pose(world)` (fixed world orientation) directly above `main`.
- **Triggers**: `on time(t)`, `on spell_time(t)`, `on spawn`, `on expire`, `on every(dt [, start:, count:])`, `on enter(tag_expr, radius)`, `on exit(...)`, and `on wall_hit { reflect(restitution, max_bounces) }` (actions: `speed_scale`, `set_speed`, `turn`, `accel`, `stop`, `color`, `emissive`, `homing`, `burst`, `kill`, `reset`).

---

## 3. Bindings (`extern` & `main` Parameters)

### Built-in Assets (Pre-bound)

| Symbol | Mesh / Style | Symbol | Mesh / Style |
| :--- | :--- | :--- | :--- |
| `orb` | 3D sphere bullet | `beam_rainbow` | Animated rainbow beam |
| `orb_glow` | Soft luminous orb | `beam_laser` | Colored volumetric laser |
| `star_5` | 3D 5-point star | `beam_solid` | Solid energy beam |
| `diamond` | 3D crystal shard | `rice` | Directional rice bullet |
| `energy_ring` | 3D torus ring | `amulet` | Directional card bullet |
| `sparkle_4` | 4-point sparkle | `butterfly` | 3D butterfly bullet |
| `heart` | 3D heart bullet | `crescent` | 3D crescent bullet |
| `knife` | 3D throwing knife | `arrow` | 3D arrow with fletching |
| `scale` | 3D fish-scale bullet | `kunai` | 3D kunai with tail ring |
| `oval` | 3D plump oval bullet | | |

### Built-in Entity Tags (Pre-bound)
- `living` — alive `LivingEntity` instances near active casts
- `player` — `ServerPlayer` instances
- `caster` — the entity that cast the pattern

### Binding Custom Symbols on `KisekiPattern`

When a `.dmk` file declares custom `extern` symbols (such as `extern { tag { undead } anchor { boss_hand } }`) or `main(rank = 0.5)` parameters, bind them before calling `.register()`:

```java
public static final KisekiPattern HOLY_SEEKER = Kiseki.pattern("mymod:holy_seeker", dmkSource)
    .bindAsset("custom_sigil", 14)
    .bindMaterial("holy_glow", 2)
    .bindParam("rank", 0.75)
    .bindAnchor("boss_hand")
    .bindTag("undead", entity -> entity.getType().is(EntityTypeTags.UNDEAD))
    .damage(8.0f)
    .onHit(ev -> { /* ... */ })
    .register();

// Attach a dynamic anchor to follow a moving entity every server tick:
long castId = HOLY_SEEKER.cast(boss);
Kiseki.attachAnchor(boss.level(), castId, "boss_hand", boss);
```

### Custom 3D Meshes (`.obj`), 2D Textures & Shaders

To register a custom Wavefront `.obj` bullet mesh (with optional `vt` UVs, automatically bound to `extern { asset { <symbol> } }`), bind a 2D resource-pack texture, or register a custom resource-pack GLSL shader (compiled to SPIR-V by RenderPearl):

```java
// Load a `.obj` mesh from `assets/mymod/models/kiseki/rose.obj` (or use `registerMeshObjSource` for inline strings):
int roseId = Kiseki.registerMeshObj(
    "rose_petal",
    Identifier.fromNamespaceAndPath("mymod", "models/kiseki/rose.obj"),
    true
);
// styleMode: 0 = standard, 1 = orb_glow, 2 = amulet, 3 = laser, 4 = rainbow_laser
Kiseki.registerMeshMaterial(roseId, 0.55f, 1.35f, 0, 3.0f);

// Bind a 2D PNG texture (`Sampler0`) using Kiseki's built-in textured shader:
Kiseki.bindMeshTexture(roseId, Identifier.fromNamespaceAndPath("mymod", "textures/danmaku/rose.png"), false);

// Or bind a custom resource-pack shader pair (`assets/mymod/shaders/core/my_bullet.{vsh,fsh}`):
Kiseki.registerCustomShader(
    roseId,
    Identifier.fromNamespaceAndPath("mymod", "core/my_bullet"),
    Identifier.fromNamespaceAndPath("mymod", "core/my_bullet"),
    Identifier.fromNamespaceAndPath("mymod", "textures/danmaku/rose.png"), // or null
    true // additive blending
);
```

---

## 4. Events Reference

### Pattern-Scoped Callbacks vs Global Bus
- **Pattern-specific behavior** (status effects, custom damage, wall impact effects): attach `.onHit(...)`, `.onWallHit(...)`, `.onGraze(...)`, `.onEnd(...)` on `KisekiPattern`.
- **Global / cross-mod behavior** (shields, graze counters, protected zones): subscribe via `dev.kiseki.api.event.KisekiEvents`.

### Event Getters & Mutators

| Event | Getters / Fields | Mutable Controls |
| :--- | :--- | :--- |
| `KisekiSpellCastEvent` | `getPatternName()`, `getLevel()`, `getCaster()`, `ox/oy/oz`, `yaw_deg`, `pitch_deg`, `caster_entity_id` | `setCancelled(bool)` |
| `KisekiBulletHitEvent` | `getPatternName()`, `getShotName()`, `getLevel()`, `getCaster()`, `getTarget()` (`LivingEntity`), `getCastId()`, `getUnitId()`, `getHitX/Y/Z()`, `getVelocityX/Y/Z()` | `setDamage(float)`, `setDespawnBullet(bool)`, `setCancelled(bool)` |
| `KisekiGrazeEvent` | `getPatternName()`, `getShotName()`, `getLevel()`, `getCaster()`, `getPlayer()`, `getCastId()`, `getUnitId()`, `getGrazeX/Y/Z()` | *(read-only, deduplicated per bullet & player)* |
| `KisekiBulletWallHitEvent` | `getPatternName()`, `getShotName()`, `getLevel()`, `getCaster()`, `getCastId()`, `getUnitId()`, `getHitX/Y/Z()`, `getVelocityX/Y/Z()` | `setDespawnBullet(bool)`, `setCancelled(bool)` |
| `KisekiSpellEndEvent` | `getPatternName()`, `getLevel()`, `cast_id`, `cancelled` | *(read-only)* |

---

## 5. Data-Pack Loading, Shared Libraries & `/reload`

`.dmk` patterns and shared library modules follow standard Minecraft data-pack conventions and reload automatically on `/reload` (or `/kiseki reload`):

1. Place playable patterns at `data/mymod/kiseki/patterns/my_attack.dmk` inside your mod resources or a world data pack.
2. *(Optional)* Place reusable constants, palettes, SDFs, `shot`s, and `behavior`s under `data/mymod/kiseki/lib/common.dmk`, and import them from patterns with `use { orb_sdf, PALETTE } from "../lib/common"` (or `use * from "../lib/common"`). Libraries are preloaded before patterns and are not registered as castable spells.
3. Run `/kiseki watch on` for automatic OS-native hot-reload on save (edits under `kiseki/lib/` also refresh dependent patterns), or run `/kiseki reload` (or vanilla `/reload`).
4. Preview visually with `/kiseki preview mymod:my_attack`, inspect bindings with `/kiseki info mymod:my_attack`, or tune runtime settings with `/kiseki config`.
5. To attach Java callbacks or cast a data-pack pattern from code, use `Kiseki.lookup("mymod:my_attack")`:

```java
KisekiPattern external = Kiseki.lookup("mymod:my_attack")
    .damage(5.0f)
    .onHit(ev -> { /* ... */ });

external.cast(player);
```
