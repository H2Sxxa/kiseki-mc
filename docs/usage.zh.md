# Kiseki MC 开发与使用指南

[English](usage.md) | 简体中文

本指南介绍 `.dmk` 弹幕编写、自定义资源/标签/参数绑定、事件回调以及在物品、怪物 AI 或整合包配置中的调用方式。

> **可视化编辑器**：[H2Sxxa/kiseki](https://github.com/H2Sxxa/kiseki) 仓库（[Releases](https://github.com/H2Sxxa/kiseki/releases)）提供独立的 **Kiseki Studio**，支持 3D 预览、时间轴拖动与 `.dmk` LSP 补全，编辑完成后可放入模组或数据包的 `data/<namespace>/kiseki/patterns/`。

---

## 1. 快速接入（物品 / 武器模组）

通过 `dev.kiseki.api.Kiseki`，可以将 `.dmk` 源码、默认伤害、自定义绑定和该弹幕专属的事件回调组合在同一处注册：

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
            // 撞墙时生成粒子、播放音效，或调用 ev.setDespawnBullet(false) 保留弹幕
        })
        .register();
}
```

在 `Item` 或怪物 AI 中调用施放：

```java
public class FrostWandItem extends Item {
    @Override
    public InteractionResult use(Level level, Player player, InteractionHand hand) {
        if (!level.isClientSide()) {
            // 自动读取维度、眼睛位置、视线 yaw/pitch，并排除施法者自伤
            FrostWandPatterns.FROST_BOLT.cast(player);
        }
        return InteractionResult.SUCCESS;
    }
}
```

对于方块实体、陷阱、炮台或指定世界坐标：

```java
// 仅指定坐标（适合球形、环形等对称弹幕）：
long castId = FrostWandPatterns.FROST_BOLT.castAt(serverLevel, x, y, z);

// 指定坐标 + 朝向角度（yaw / pitch）：
long directedId = FrostWandPatterns.FROST_BOLT.castAt(serverLevel, x, y, z, yawDeg, pitchDeg);

// 完整控制（附带施法者实体 ID，无施法者传 -1）：
long ownedId = FrostWandPatterns.FROST_BOLT.castAt(serverLevel, x, y, z, yawDeg, pitchDeg, casterEntityId);
```

---

## 2. 编写 `.dmk` 弹幕

无论是单发子弹还是多阶段 Boss 攻击，都统一使用 `.dmk` 模块与 `main` 入口块定义。总时长由所有发射的起始时间与 `lifetime` 自动推导，无需声明 `duration`。

### 单发弹幕示例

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

### 多阶段弹幕示例（参数化 `shot`、光束与可组合 `behavior`）

```dmk
extern {
    asset { beam_rainbow, energy_ring, star_5 }
    tag { living, caster }
}

let CYAN = hsv(190.0, 0.85, 1.0)
let BEAM_LEN = 40.0

shot main_beam {
    trajectory: static()
    sdf: beam(length: BEAM_LEN, radius: 1.75)   // 沿 +X 方向的胶囊光束
    lifetime: envelope(5.0, telegraph: 1.2, expand: 0.18, collapse: 0.35)
    color: rgb(255, 250, 240)
    emissive: 3.6
    asset: beam_rainbow
    hit: pierce                                 // 穿透目标不消弹
}

shot shock_ring {
    trajectory: linear(18.0)
    sdf: ring(2.2)                              // 圆环 SDF 简写
    lifetime: 1.5
    color: CYAN
    asset: energy_ring
    hit: none                                   // 纯视觉，跳过碰撞
}

behavior sharp_turn {
    on time(0.8) {
        turn(yaw: 35.0, pitch: 5.0)             // 解析式转向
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

### `.dmk` 语法要点
- **类型化 `let` 常量与列表**：支持标量（`let SPD = lerp(8.0, 12.0, 0.5)`）、颜色（`let CYAN = hsv(190.0, 0.85, 1.0)`）、3D 向量（`(0.5, 0.0, 0.0)`）、一等 `Sdf`/`Trajectory` 值，以及编译期列表（`[a, b, ...spread]`、`list.rev` / `list.slice` / `list.range` / `list.fill` / `list.len`、`for item in list`）。
- **参数化 `shot` 与内联覆写**：通过 `shot name(p1, p2) { ... }` 定义参数化模板，并可直接用 `base_shot { color: ..., scale: ... }` 内联派生变体。
- **可组合 `behavior`**：将动态触发器与静态 `shot` 解耦，支持 `b1 + b2` 组合与 `shot_expr with b` 附加。
- **相对路径模块导入**：通过 `use { a, b } from "../lib/common"` 或 `use * from "../lib/common"` 跨文件复用常量、SDF、弹种与行为。
- **SDF 原语**：`sphere(r)`、`beam(length: L, radius: R[, centered: true])`、`ring(r)`、`capsule((ax,ay,az), (bx,by,bz), radius: r)`。
- **发射阵列**：`point`、`ring`、`fan`（默认沿 `+X` 居中）、`sphere`、`spiral`、`line`、`polygon`、`star`、`helix`、`grid`。
- **碰撞策略**：`hit: despawn`（默认）、`hit: pierce`、`hit: none`。
- **施放朝向策略**：在 `main` 上方标注 `@pose(look)`（默认，跟随完整目光 yaw+pitch）、`@pose(horizontal)`（仅跟随水平 yaw，忽略抬头/低头 pitch）或 `@pose(world)`（固定世界水平朝向）。
- **触发器**：`on time(t)`、`on spell_time(t)`、`on spawn`、`on expire`、`on every(dt [, start:, count:])`、`on enter(tag_expr, radius)`、`on exit(...)`、`on wall_hit { reflect(restitution, max_bounces) }`（动作：`speed_scale`、`set_speed`、`turn`、`accel`、`stop`、`color`、`emissive`、`homing`、`burst`、`kill`、`reset`）。

---

## 3. 自定义绑定（`extern` 与 `main` 参数）

### 内置视觉资源（自动预绑定）

| 符号名 | 样式 | 符号名 | 样式 |
| :--- | :--- | :--- | :--- |
| `orb` | 3D 球弹 | `beam_rainbow` | 动态彩虹光束 |
| `orb_glow` | 柔和光玉 | `beam_laser` | 彩色体积激光 |
| `star_5` | 3D 五角星弹 | `beam_solid` | 实心能量光束 |
| `diamond` | 3D 菱形晶弹 | `rice` | 方向性米弹 |
| `energy_ring` | 3D 圆环 | `amulet` | 方向性札弹 |
| `sparkle_4` | 四芒星 | `butterfly` | 3D 蝶弹 |
| `heart` | 3D 心弹 | `crescent` | 3D 新月弹 |
| `knife` | 3D 飞刀弹 | `arrow` | 3D 矢弹（箭弹） |
| `scale` | 3D 鳞弹 | `kunai` | 3D 苦无弹 |
| `oval` | 3D 椭圆弹 | | |

### 内置实体标签（自动预绑定）
- `living`：活跃弹幕范围内所有存活的 `LivingEntity`
- `player`：所有 `ServerPlayer`
- `caster`：本次施放该弹幕的施法者实体

### 在 `KisekiPattern` 注册链中绑定自定义符号

若 `.dmk` 声明了自定义 `extern`（如 `extern { tag { undead } anchor { boss_hand } }`）或 `main(rank = 0.5)` 参数，可在 `.register()` 前链式绑定：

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

// 将动态锚点绑定到移动实体，服务端每 tick 自动同步位置与速度：
long castId = HOLY_SEEKER.cast(boss);
Kiseki.attachAnchor(boss.level(), castId, "boss_hand", boss);
```

### 自定义 3D 网格（`.obj`）、2D 纹理贴图与自定义着色器

可注册 Wavefront `.obj` 文本（支持 `vt` UV，自动绑定到 `extern { asset { <symbol> } }`）、绑定资源包 2D PNG 纹理，或绑定自定义资源包着色器（由 MC 26.4 RenderPearl 自动编译为 SPIR-V）：

```java
// 从资源包 `assets/mymod/models/kiseki/rose.obj` 加载（内联字符串可用 `registerMeshObjSource`）：
int roseId = Kiseki.registerMeshObj(
    "rose_petal",
    Identifier.fromNamespaceAndPath("mymod", "models/kiseki/rose.obj"),
    true
);
// styleMode: 0 = standard, 1 = orb_glow, 2 = amulet, 3 = laser, 4 = rainbow_laser
Kiseki.registerMeshMaterial(roseId, 0.55f, 1.35f, 0, 3.0f);

// 为任意内置或自定义 assetId 绑定 2D 贴图（Sampler0）：
Kiseki.bindMeshTexture(roseId, Identifier.fromNamespaceAndPath("mymod", "textures/danmaku/rose.png"), false);

// 或绑定自定义着色器（assets/mymod/shaders/core/my_bullet.{vsh,fsh}）：
Kiseki.registerCustomShader(
    roseId,
    Identifier.fromNamespaceAndPath("mymod", "core/my_bullet"),
    Identifier.fromNamespaceAndPath("mymod", "core/my_bullet"),
    Identifier.fromNamespaceAndPath("mymod", "textures/danmaku/rose.png"), // 无贴图可传 null
    true // 是否启用加色混合
);
```

---

## 4. 事件参考

### 局部回调与全局总线
- **单弹幕专属逻辑**（附加状态效果、自定义伤害、撞墙效果）：直接在 `KisekiPattern` 上挂 `.onHit(...)`、`.onWallHit(...)`、`.onGraze(...)`、`.onEnd(...)`。
- **全局跨模组逻辑**（护盾、保护区拦截、擦弹计分）：通过 `dev.kiseki.api.event.KisekiEvents` 订阅。

### 事件属性与可写控制

| 事件类 | 读取方法 / 字段 | 可修改控制 |
| :--- | :--- | :--- |
| `KisekiSpellCastEvent` | `getPatternName()`、`getLevel()`、`getCaster()`、`ox/oy/oz`、`yaw_deg`、`pitch_deg`、`caster_entity_id` | `setCancelled(bool)` |
| `KisekiBulletHitEvent` | `getPatternName()`、`getShotName()`、`getLevel()`、`getCaster()`、`getTarget()`（`LivingEntity`）、`getCastId()`、`getUnitId()`、`getHitX/Y/Z()`、`getVelocityX/Y/Z()` | `setDamage(float)`、`setDespawnBullet(bool)`、`setCancelled(bool)` |
| `KisekiGrazeEvent` | `getPatternName()`、`getShotName()`、`getLevel()`、`getCaster()`、`getPlayer()`、`getCastId()`、`getUnitId()`、`getGrazeX/Y/Z()` | *（只读，按弹幕与玩家自动去重）* |
| `KisekiBulletWallHitEvent` | `getPatternName()`、`getShotName()`、`getLevel()`、`getCaster()`、`getCastId()`、`getUnitId()`、`getHitX/Y/Z()`、`getVelocityX/Y/Z()` | `setDespawnBullet(bool)`、`setCancelled(bool)` |
| `KisekiSpellEndEvent` | `getPatternName()`、`getLevel()`、`cast_id`、`cancelled` | *（只读）* |

---

## 5. 数据包加载、公共库与 `/reload`

`.dmk` 弹幕与公共库模块遵循标准 Minecraft 数据包路径约定，随 `/reload`（或 `/kiseki reload`）自动重载：

1. 将可施放弹幕放入模组资源或存档数据包的 `data/mymod/kiseki/patterns/my_attack.dmk`；
2. *（可选）* 将复用的常量、色板、SDF、`shot` 与 `behavior` 放入 `data/mymod/kiseki/lib/common.dmk`，在弹幕中通过 `use { orb_sdf, PALETTE } from "../lib/common"`（或 `use * from "../lib/common"`）导入。公共库会在弹幕之前预加载，且不会被注册为可施放弹幕；
3. 游戏内执行 `/kiseki watch on` 开启系统原生文件监听自动热重载（修改 `kiseki/lib/` 时也会同步刷新依赖它的弹幕），或手动执行 `/kiseki reload`（及原版 `/reload`）；
4. 使用 `/kiseki preview mymod:my_attack` 进行无害沙盒预览，`/kiseki info mymod:my_attack` 检查绑定契约，或用 `/kiseki config` 查看与调整运行时配置；
5. 如需在 Java 中为数据包弹幕附加回调或调用，使用 `Kiseki.lookup("mymod:my_attack")`：

```java
KisekiPattern external = Kiseki.lookup("mymod:my_attack")
    .damage(5.0f)
    .onHit(ev -> { /* ... */ });

external.cast(player);
```
