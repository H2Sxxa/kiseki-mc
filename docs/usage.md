# Kiseki MC Developer & Authoring Guide

English | [简体中文](usage.zh.md)

This guide covers everything you need to author `.dmk` danmaku patterns, bind custom assets/tags/parameters, handle gameplay events, and fire patterns from Minecraft items, mobs, or commands.

> **Tip — Visual `.dmk` Editor**: Download **[Kiseki Studio](https://github.com/H2Sxxa/kiseki/releases)** from the [H2Sxxa/kiseki](https://github.com/H2Sxxa/kiseki) repository to author `.dmk` patterns with a real-time 3D viewport, timeline scrubbing, and full LSP completions before dropping them into `config/kiseki/spells/` or your mod.

---

## 1. 60-Second Quick Start (Item / Weapon Modding)

With `dev.kiseki.api.Kiseki`, a pattern's `.dmk` source, damage, custom bindings, and scoped event callbacks live together in **one self-contained declaration**:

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
        import asset { star_5 }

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

        pattern frost_bolt {
            emit frost_fan(at: 0.0)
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

Then fire it in **one line** from your `Item` (or Boss AI):

```java
public class FrostWandItem extends Item {
    @Override
    public InteractionResult use(Level level, Player player, InteractionHand hand) {
        if (!level.isClientSide()) {
            // Automatically reads dimension, eye position, yaw/pitch, and excludes `player` from self-hit
            FrostWandPatterns.FROST_BOLT.cast(player);
        }
        return InteractionResult.SUCCESS;
    }
}
```

For turrets, command blocks, or arbitrary world coordinates:

```java
long castId = FrostWandPatterns.FROST_BOLT.castAt(serverLevel, x, y, z, yawDeg, pitchDeg, casterEntityId);
```

---

## 2. Writing `.dmk` Patterns

Every danmaku unit—from a single player option needle to a multi-phase boss attack—is a `.dmk` `pattern`. Total duration is **automatically inferred** from the emitted shots' birth times and lifetimes.

### Minimal Single-Shot Pattern (Option / Familiar Bullet)

```dmk
import asset { rice }

shot needle {
    trajectory: linear(24.0)
    sdf: sphere(0.14)
    lifetime: 1.4
    color: hsv(350.0, 0.85, 1.0)
    emissive: 2.5
    asset: rice
}

pattern option_needle {
    emit needle(at: 0.0)
}
```

### Multi-Phase Pattern with Parameterized Shots, Beams, and Triggers

```dmk
import asset { beam_rainbow, energy_ring, star_5 }
import tag { living, caster }

let CYAN = hsv(190.0, 0.85, 1.0)
let BEAM_LEN = 40.0

shot main_beam {
    trajectory: static()
    sdf: beam(length: BEAM_LEN, radius: 1.75)   // volumetric beam along +X
    lifetime: 5.0
    envelope: (telegraph: 1.2, expand: 0.18, collapse: 0.35)
    color: rgb(255, 250, 240)
    emissive: 3.6
    asset: beam_rainbow
    hit: pierce                                 // pierces targets without despawning
}

shot shock_ring {
    trajectory: linear(18.0)
    sdf: ring(2.2)                              // concise shockwave ring SDF
    lifetime: 1.5
    color: CYAN
    asset: energy_ring
    hit: none                                   // pure visual, zero collision cost
}

shot star(hue, spd) {
    trajectory: linear(spd)
    sdf: sphere(0.28)
    lifetime: 3.0
    color: hsv(hue, 0.85, 1.0)
    asset: star_5
    on time(0.8) {
        turn(yaw: 35.0, pitch: 5.0)             // analytical heading turn (zero integration)
        set_speed: 14.0
    }
}

emitter star_volley {
    repeat 7 fan(spread: 60.0, radius: 1.0): alt(star(48.0, 10.0), star(190.0, 11.5), star(320.0, 9.5))
}

pattern master_spark_mini {
    phase charge {
        emit main_beam(at: 0.0)
    }
    phase blast {
        emit shock_ring(at: 1.25, repeat: 6, every: 0.4)
        emit star_volley(at: 1.3, repeat: 4, every: 0.6)
    }
}
```

### Key `.dmk` Features Summary
- **Typed `let` constants**: scalars (`let SPD = lerp(8.0, 12.0, 0.5)`), colors (`let CYAN = hsv(190.0, 0.85, 1.0)`), and 3D vectors (`let OFFSET = (0.5, 0.0, 0.0)`).
- **Parameterized `shot name(p1, p2)`**: instantiate inline in `alt(...)` / `repeat ... :` or inherit via `shot child : parent(a, b) { ... }` (supports positional and named args).
- **SDF primitives**: `sphere(r)`, `beam(length: L, radius: R[, centered: true])`, `ring(r)`, `capsule((ax,ay,az), (bx,by,bz), radius: r)`.
- **10 spawn patterns**: `point`, `ring`, `fan` (auto-centered on `+X`), `sphere`, `spiral`, `line`, `polygon`, `star`, `helix`, `grid`.
- **Hit policies**: `hit: despawn` (default), `hit: pierce` (lasers), `hit: none` (visual-only).
- **Triggers**: `on time(t) { speed_scale, set_speed, turn(yaw, pitch), accel, color, emissive, homing(tag, speed), burst(emitter), kill, reset }`, `on enter(tag_expr, radius) { ... }`, `on exit(...)`, `on wall_hit: reflect(restitution, max_bounces)`.

---

## 3. Bindings (`import asset / material / parameter / tag`)

### Built-in Assets (Pre-bound Automatically)

| Symbol | Visual Style | Symbol | Visual Style |
| :--- | :--- | :--- | :--- |
| `orb` | Classic 3D jewel sphere | `beam_rainbow` | Animated Master Spark rainbow beam |
| `orb_glow` | Soft luminous light orb | `beam_laser` | Volumetric colored laser |
| `star_5` | Spinning 3D 5-point star | `beam_solid` | Solid energy beam |
| `diamond` | Spinning 3D crystal shard | `rice` | Directional rice bullet |
| `energy_ring` | 3D torus shockwave ring | `amulet` | Directional talisman card |
| `sparkle_4` | 4-point sparkle crystal | `butterfly` | 3D butterfly bullet |
| `heart` | 3D heart bullet | `crescent` | 3D crescent blade |

### Built-in Entity Tags (Pre-bound Automatically)
- `living` — all alive `LivingEntity` instances near active casts
- `player` — all `ServerPlayer` instances
- `caster` — the entity that cast the pattern

### Binding Custom Symbols on `KisekiPattern`

If your `.dmk` declares custom `import` symbols (e.g. `import tag { undead }`, `import parameter { rank }`), bind them directly in the registration chain before `.register()`:

```java
public static final KisekiPattern HOLY_SEEKER = Kiseki.pattern("mymod:holy_seeker", dmkSource)
    .bindAsset("custom_sigil", 14)
    .bindMaterial("holy_glow", 2)
    .bindParam("rank", 0.75)
    .bindTag("undead", entity -> entity.getType().is(EntityTypeTags.UNDEAD))
    .damage(8.0f)
    .onHit(ev -> { /* ... */ })
    .register();
```

---

## 4. Events Reference

### Scoped Callbacks vs Global Event Bus
- **Pattern-specific logic** (weapon effects, custom damage, wall explosions): attach `.onHit(...)`, `.onWallHit(...)`, `.onGraze(...)`, `.onEnd(...)` directly on your `KisekiPattern` handle.
- **Cross-cutting global logic** (shields, anti-danmaku barriers, graze scoreboards): subscribe via `dev.kiseki.api.event.KisekiEvents`.

### Available Event Getters & Mutators

| Event | Getters | Mutable Controls |
| :--- | :--- | :--- |
| `KisekiSpellCastEvent` | `getPatternName()`, `getLevel()`, `getCaster()`, `ox/oy/oz`, `yaw_deg`, `pitch_deg`, `caster_entity_id` | `setCancelled(bool)` |
| `KisekiBulletHitEvent` | `getPatternName()`, `getLevel()`, `getCaster()`, `getTarget()` (`LivingEntity`), `cast_id`, `unit_id`, `hit_x/y/z` | `setDamage(float)`, `setDespawnBullet(bool)`, `setCancelled(bool)` |
| `KisekiGrazeEvent` | `getPatternName()`, `getLevel()`, `getCaster()`, `getPlayer()`, `cast_id`, `unit_id`, `graze_x/y/z` | *(read-only, deduplicated per bullet & player)* |
| `KisekiBulletWallHitEvent` | `getPatternName()`, `getLevel()`, `getCaster()`, `cast_id`, `unit_id`, `hit_x/y/z` | `setDespawnBullet(bool)`, `setCancelled(bool)` |
| `KisekiSpellEndEvent` | `getPatternName()`, `getLevel()`, `cast_id`, `cancelled` | *(read-only)* |

---

## 5. Hot-Reload & Modpack Patterns (`config/kiseki/spells/`)

You can also drop `.dmk` files directly into `config/kiseki/spells/` (without writing any Java) and hot-reload them live in-game:

1. Save `config/kiseki/spells/my_attack.dmk`.
2. Run `/kiseki reload` in chat.
3. Test with `/kiseki cast my_attack` or inspect required bindings with `/kiseki info my_attack`.
4. To attach Java callbacks or cast a disk-loaded pattern from code, use `Kiseki.lookup("my_attack")`:

```java
KisekiPattern external = Kiseki.lookup("my_attack")
    .damage(5.0f)
    .onHit(ev -> { /* ... */ });

external.cast(player);
```
