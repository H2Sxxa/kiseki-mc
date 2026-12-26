# Kiseki MC 开发与使用指南

[English](usage.md) | 简体中文

本指南介绍如何编写 `.dmk` 弹幕程序、绑定自定义资源/标签/参数、监听玩法事件，以及如何在物品、怪物 AI 或整合包中调用 Kiseki MC。

> **提示 — 可视化编辑器**：推荐前往 [H2Sxxa/kiseki](https://github.com/H2Sxxa/kiseki) 仓库（[Releases 下载](https://github.com/H2Sxxa/kiseki/releases)）获取 **Kiseki Studio**，支持实时 3D 预览、时间轴拖拽与完整 `.dmk` LSP 补全，调完直接放入 `config/kiseki/spells/` 或嵌入你的模组。

---

## 1. 60 秒快速上手（物品 / 武器模组接入）

通过 `dev.kiseki.api.Kiseki`，一份弹幕的 `.dmk` 源码、默认伤害、自定义绑定和专属事件回调全部聚合在**同一处声明**：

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
            // 撞墙时生成粒子、播放音效，或调用 ev.setDespawnBullet(false) 阻止消弹
        })
        .register();
}
```

然后在你的 `Item`（或 Boss AI）里**一行代码施放**：

```java
public class FrostWandItem extends Item {
    @Override
    public InteractionResult use(Level level, Player player, InteractionHand hand) {
        if (!level.isClientSide()) {
            // 自动获取维度、眼睛坐标、视线 yaw/pitch，并自动豁免施法者自身受伤
            FrostWandPatterns.FROST_BOLT.cast(player);
        }
        return InteractionResult.SUCCESS;
    }
}
```

如果是炮台、方块或任意世界坐标发射：

```java
long castId = FrostWandPatterns.FROST_BOLT.castAt(serverLevel, x, y, z, yawDeg, pitchDeg, casterEntityId);
```

---

## 2. 编写 `.dmk` 弹幕程序

无论是 1 颗子机针弹、法杖散射，还是多阶段 Boss 大招，在 Kiseki 中统一都是一个 `.dmk` `pattern`。总时长会**根据所有发射的起始时间与 `lifetime` 自动推导**，无需手写 `duration`。

### 极简单发弹幕（子机 / 普攻子弹）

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

### 多阶段弹幕（参数化 `shot` + 体积激光 + 定时转向）

```dmk
import asset { beam_rainbow, energy_ring, star_5 }
import tag { living, caster }

let CYAN = hsv(190.0, 0.85, 1.0)
let BEAM_LEN = 40.0

shot main_beam {
    trajectory: static()
    sdf: beam(length: BEAM_LEN, radius: 1.75)   // 沿 +X 方向的体积激光
    lifetime: 5.0
    envelope: (telegraph: 1.2, expand: 0.18, collapse: 0.35)
    color: rgb(255, 250, 240)
    emissive: 3.6
    asset: beam_rainbow
    hit: pierce                                 // 穿透目标不消弹
}

shot shock_ring {
    trajectory: linear(18.0)
    sdf: ring(2.2)                              // 冲击波光环简写
    lifetime: 1.5
    color: CYAN
    asset: energy_ring
    hit: none                                   // 纯视觉装饰，零碰撞开销
}

shot star(hue, spd) {
    trajectory: linear(spd)
    sdf: sphere(0.28)
    lifetime: 3.0
    color: hsv(hue, 0.85, 1.0)
    asset: star_5
    on time(0.8) {
        turn(yaw: 35.0, pitch: 5.0)             // 解析式瞬时偏转（零逐帧积分）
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

### `.dmk` 常用特性速查
- **类型化 `let` 常量**：支持标量（`let SPD = lerp(8.0, 12.0, 0.5)`）、颜色（`let CYAN = hsv(190.0, 0.85, 1.0)`）与 3D 向量（`let OFFSET = (0.5, 0.0, 0.0)`）。
- **编译期参数化 `shot name(p1, p2)`**：可在 `alt(...)` / `repeat ... :` 中内联实例化，或通过 `shot child : parent(a, b) { ... }` 继承（支持位置参数与命名参数）。
- **SDF 原语**：`sphere(r)`、`beam(length: L, radius: R[, centered: true])`、`ring(r)`、`capsule((ax,ay,az), (bx,by,bz), radius: r)`。
- **10 种 3D 发射阵列**：`point`、`ring`、`fan`（默认沿 `+X` 自动居中）、`sphere`、`spiral`、`line`、`polygon`、`star`、`helix`、`grid`。
- **碰撞策略**：`hit: despawn`（默认命中消弹）、`hit: pierce`（激光穿透）、`hit: none`（纯视觉跳过碰撞）。
- **触发器**：`on time(t) { speed_scale, set_speed, turn(yaw, pitch), accel, color, emissive, homing(tag, speed), burst(emitter), kill, reset }`、`on enter(tag_expr, radius) { ... }`、`on exit(...)`、`on wall_hit: reflect(restitution, max_bounces)`。

---

## 3. 自定义绑定（`import asset / material / parameter / tag`）

### 内置视觉资源（自动预绑定）

| 符号名 | 外观样式 | 符号名 | 外观样式 |
| :--- | :--- | :--- | :--- |
| `orb` | 经典 3D 宝石球弹 | `beam_rainbow` | 魔炮动态彩虹光束 |
| `orb_glow` | 柔和发光光玉 | `beam_laser` | 体积彩色激光 |
| `star_5` | 旋转 3D 五角星弹 | `beam_solid` | 实心能量光束 |
| `diamond` | 旋转 3D 菱形晶弹 | `rice` | 方向性米弹 |
| `energy_ring` | 3D 圆环冲击波 | `amulet` | 方向性札弹 |
| `sparkle_4` | 四芒星晶弹 | `butterfly` | 3D 蝶弹 |
| `heart` | 3D 心弹 | `crescent` | 3D 新月刃弹 |

### 内置实体标签（自动预绑定）
- `living`：活跃弹幕范围内所有存活的 `LivingEntity`
- `player`：所有 `ServerPlayer`
- `caster`：本次施放该弹幕的施法者实体

### 在 `KisekiPattern` 注册流中绑定自定义符号

当 `.dmk` 声明了自定义 `import`（如 `import tag { undead }`、`import parameter { rank }`），直接在 `.register()` 前链式绑定即可：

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

## 4. 事件系统参考

### 局部回调 vs 全局总线
- **单个武器/弹幕的专属逻辑**（附加药水、定制伤害、撞墙爆炸）：直接在 `KisekiPattern` 上挂 `.onHit(...)`、`.onWallHit(...)`、`.onGraze(...)`、`.onEnd(...)`。
- **全局跨模组逻辑**（护盾减伤、反弹幕结界、全服擦弹计分）：订阅 `dev.kiseki.api.event.KisekiEvents`。

### 事件属性与可写控制项

| 事件类 | 读取方法 / 字段 | 可修改控制 |
| :--- | :--- | :--- |
| `KisekiSpellCastEvent` | `getPatternName()`、`getLevel()`、`getCaster()`、`ox/oy/oz`、`yaw_deg`、`pitch_deg`、`caster_entity_id` | `setCancelled(bool)` |
| `KisekiBulletHitEvent` | `getPatternName()`、`getLevel()`、`getCaster()`、`getTarget()`（`LivingEntity`）、`cast_id`、`unit_id`、`hit_x/y/z` | `setDamage(float)`、`setDespawnBullet(bool)`、`setCancelled(bool)` |
| `KisekiGrazeEvent` | `getPatternName()`、`getLevel()`、`getCaster()`、`getPlayer()`、`cast_id`、`unit_id`、`graze_x/y/z` | *（只读，按弹幕与玩家自动去重）* |
| `KisekiBulletWallHitEvent` | `getPatternName()`、`getLevel()`、`getCaster()`、`cast_id`、`unit_id`、`hit_x/y/z` | `setDespawnBullet(bool)`、`setCancelled(bool)` |
| `KisekiSpellEndEvent` | `getPatternName()`、`getLevel()`、`cast_id`、`cancelled` | *（只读）* |

---

## 5. 热重载与整合包用法（`config/kiseki/spells/`）

不需要写任何 Java 代码，也能直接把 `.dmk` 放进磁盘热加载：

1. 将文件放入 `config/kiseki/spells/my_attack.dmk`；
2. 游戏内执行 `/kiseki reload`；
3. 用 `/kiseki cast my_attack` 试射，或 `/kiseki info my_attack` 查看缺失的绑定与注释；
4. 如果需要从 Java 给磁盘热加载的弹幕挂回调或调用，使用 `Kiseki.lookup("my_attack")`：

```java
KisekiPattern external = Kiseki.lookup("my_attack")
    .damage(5.0f)
    .onHit(ev -> { /* ... */ });

external.cast(player);
```
