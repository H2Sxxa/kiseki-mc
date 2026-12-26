# Kiseki MC

[English](README.md) | 简体中文

面向 Minecraft 26.4+（NeoForge & Fabric）的 3D 解析式弹幕库模组，底层基于 Rust 连续时间弹幕内核 [Kiseki](https://github.com/H2Sxxa/kiseki)，通过 [Mocha](https://github.com/H2Sxxa/mocha) 编译为 JVM 字节码。

Kiseki MC 不为每颗弹幕创建 Minecraft `Entity` 或逐 tick 积分位置，而是将声明式 `.dmk` 弹幕编译为不可变的闭式轨迹按需实时求值，在客户端通过 RenderPearl 硬件实例化渲染，在服务端执行连续时间 SDF 碰撞判定。

---

## 技术概览

| 模块 | 实现方式 |
| :--- | :--- |
| **运动内核** | Rust 不可变闭式 `f64` 轨迹按需 `O(1)` 求值；客户端帧率无关，与游戏暂停及 `/tick freeze` 同步 |
| **客户端渲染** | RenderPearl 硬件实例化：10 种内置 3D 网格常驻静态顶点缓冲（每实例 48 字节），3-Pass 着色器（核心、外壳、加色泛光）与远距 Billboard LOD |
| **碰撞与地形** | 服务端连续时间扫掠 SDF 查询（球体与 3D 胶囊光束），Rayon 多核并行、体素地形同步、按弹幕单位去重擦弹 |
| **联机同步** | 按维度隔离的 `kiseki:sync`（`CustomPacketPayload`）；通过紧凑的 `EnterCast` 包（约 50 字节）配合同 tick 合包同步，客户端确定性重放 |
| **弹幕编写** | 声明式 `.dmk` DSL，内置数学函数、`hsv()`、10 种发射阵列（`point`、`ring`、`fan`、`spiral`、`sphere`、`line`、`polygon`、`star`、`helix`、`grid`）、参数化 `shot`、激光 `envelope` 与 `/kiseki reload` 热重载 |

---

## 功能特性

- **内置 3D 网格与光束**：`orb`、`orb_glow`、`star_5`、`diamond`、`energy_ring`、`sparkle_4`、`beam_rainbow`、`beam_laser`、`beam_solid`、`rice`、`amulet`、`butterfly`、`heart`、`crescent`。方向性弹幕自动沿 3D 速度切线对齐。
- **按弹幕配置碰撞策略（`hit: despawn | pierce | none`）**：普通弹幕命中实体或方块后消弹，激光可穿透目标，纯视觉效果可跳过碰撞计算。
- **NeoForge + Fabric 26.4 通用 JAR**：同一 JAR 内置 `META-INF/neoforge.mods.toml` 与 `fabric.mod.json`，共享同一套 Rust 内核、着色器与多平台原生库。
- **多维度与独立服务端支持**：每个 `ServerLevel` 维护独立的仿真世界、体素快照与 `kiseki:sync` 广播；渲染逻辑隔离在 `Dist.CLIENT` / `ClientModInitializer`。
- **加载器无关的 Java API（`dev.kiseki.api.*`）**：注册弹幕、绑定自定义标签/资源/参数及订阅玩法事件均使用标准 Java Lambda，不耦合 NeoForge 或 Fabric API。

---

## 使用 Kiseki Studio 编写与预览 `.dmk`

如需在游戏外可视化编写和调试 `.dmk` 弹幕，可使用配套桌面工具 **[Kiseki Studio](https://github.com/H2Sxxa/kiseki)**，提供 3D `wgpu` 预览视口、时间轴拖动、`.dmk` LSP 补全与报错检查以及 `.world` 场景测试。

- **仓库地址**：[https://github.com/H2Sxxa/kiseki](https://github.com/H2Sxxa/kiseki)（`studio/`）
- **发布下载**：[https://github.com/H2Sxxa/kiseki/releases](https://github.com/H2Sxxa/kiseki/releases)
- **常见流程**：在 Kiseki Studio 中编辑并预览 `.dmk` → 保存至模组或数据包的 `data/<namespace>/kiseki/patterns/` → 游戏内执行 `/reload`（或 `/kiseki reload`）。

---

## 游戏内命令

将 `.dmk` 文件放入模组或数据包的 `data/<namespace>/kiseki/patterns/<name>.dmk` 中，执行 `/reload`（或 `/kiseki reload`）即可加载。

| 命令 | 说明 |
| :--- | :--- |
| `/kiseki demo` | 沿当前准星方向施放内置演示弹幕 |
| `/kiseki cast <name>` | 沿当前视角（yaw / pitch）施放指定 `.dmk` 弹幕（如 `kiseki:demo`） |
| `/kiseki info <name>` | 查看弹幕的 `BindingManifest`（资源、标签、锚点、参数与 `///` 文档注释） |
| `/kiseki reload` | 重新加载所有数据包中的 `data/<namespace>/kiseki/patterns/*.dmk` |
| `/kiseki list` | 列出已注册弹幕名称及编译实例数 |
| `/kiseki status` | 查看活跃施法数、GPU 段数与体素 epoch |
| `/kiseki clear` | 清除所有维度中的活跃弹幕 |

---

## Java API 概览

完整的 `.dmk` 语法、自定义绑定（`bindAsset`/`bindParam`/`bindTag`）与事件说明见 **[docs/usage.zh.md](docs/usage.zh.md)**。

### 1. 注册与施放弹幕（`dev.kiseki.api.Kiseki`）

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

// 在 Item.use() 或怪物 AI 中调用（自动使用施法者维度、眼睛位置、视线朝向，并排除自伤）：
FROST_BOLT.cast(player);
```

### 2. 全局事件监听（`dev.kiseki.api.event.KisekiEvents`）

护盾减伤、擦弹统计、保护区拦截等跨弹幕逻辑可通过 `KisekiEvents` 全局订阅。事件对象提供强类型 `getLevel()`、`getCaster()`、`getTarget()`、`getPlayer()` 与 `getPatternName()`：

```java
import dev.kiseki.api.event.KisekiEvents;

KisekiEvents.onSpellCast(ev -> { if (isSafeZone(ev.ox, ev.oy, ev.oz)) ev.setCancelled(true); });
KisekiEvents.onBulletHit(ev -> { if (ev.getTarget() == myBoss) ev.setDamage(ev.getDamage() * 0.5f); });
KisekiEvents.onGraze(ev -> awardGrazeScore(ev.getPlayer()));
KisekiEvents.onBulletWallHit(ev -> spawnWallSpark(ev.getLevel(), ev.hit_x, ev.hit_y, ev.hit_z));
KisekiEvents.onSpellEnd(ev -> onPatternFinished(ev.getPatternName(), ev.cast_id));
```

---

## 配置文件（`config/kiseki.toml`）

首次启动自动生成：

```toml
enabled = true
max_gpu_segments = 65536
default_hit_damage = 2.0
player_hitbox_radius = 0.25
player_graze_radius = 0.90
friendly_fire = false
```

---

## 仓库结构

| Crate | 职责 |
| :--- | :--- |
| `crates/kiseki-mc-core` | 纯 Rust 调度器（`ServerScheduler` / `ClientScheduler`）、双半径 AOI、`SyncPacket` 编解码、PLL 时钟同步（无 MC/Mocha 依赖） |
| `crates/kiseki-mc-api` | 加载器无关的 API 桥接、静态 3D 网格库与实例打包器、`.dmk` 磁盘加载、`config/kiseki.toml` |
| `bindings/mc-26-4-sys` | 原版 MC 26.4、RenderPearl、Blaze3D、Brigadier、JOML 绑定（`bindings/mc-26-4.toml`），供 `src/common/` 使用 |
| `bindings/neoforge-26-4-sys` | NeoForge 26.4 加载器绑定（`bindings/neoforge-26-4.toml`），仅 `src/loader/neoforge/` 使用 |
| `bindings/fabric-26-4-sys` | Fabric Loader 与 Fabric API 26.4 绑定（`bindings/fabric-26-4.toml`），仅 `src/loader/fabric/` 使用 |
| `mods/kiseki-mc-26-4` | NeoForge + Fabric 26.4 通用模组：共享 `src/common/`（渲染、战斗、体素同步、命令、Payload、公共 API）及隔离的 `src/loader/{neoforge,fabric}/` 入口 |

---

## 从源码构建

需要 Rust `1.85+` 以及同级目录的 [`kiseki`](https://github.com/H2Sxxa/kiseki) 与 [`mocha`](https://github.com/H2Sxxa/mocha)：

```bash
# 运行核心调度与协议测试
cargo test -p kiseki-mc-core

# 构建 NeoForge + Fabric 26.4 通用 JAR
../mocha/target/release/mocha pack mods/kiseki-mc-26-4 --release
```

## 开源协议

采用 **MIT** 或 **Apache-2.0** 双许可协议。
