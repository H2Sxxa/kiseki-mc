# Kiseki MC

[English](README.md) | 简体中文

面向 **Minecraft 26.4+**（**NeoForge & Fabric** 通用 JAR）的 3D 解析式弹幕库与数据驱动符卡引擎，底层基于 Rust 连续时间轨迹内核 [Kiseki](https://github.com/H2Sxxa/kiseki)，通过 [Mocha](https://github.com/H2Sxxa/mocha) 编译为 JVM 字节码。

Kiseki MC 不为每颗弹幕创建 Minecraft `Entity` 或逐 tick 积分位置，而是将声明式 `.dmk` 弹幕编译为不可变的闭式轨迹按需实时求值，在客户端通过 RenderPearl 硬件实例化渲染，在服务端执行连续时间 SDF 碰撞判定。

---

## 技术概览

| 模块 | 实现方式 |
| :--- | :--- |
| **运动内核** | Rust 不可变闭式 `f64` 轨迹按需 `O(1)` 求值；客户端帧率无关，与游戏暂停及 `/tick freeze` 同步 |
| **客户端渲染** | RenderPearl 硬件实例化：19 种内置 3D 弹幕与光束网格常驻静态顶点缓冲（每实例 48 字节），3-Pass 着色器（核心、外壳、加色泛光）、自定义贴图/模型载体（`*.png` / `*.quad.png` / `*.sphere.png` / `*.obj`）与远距 Billboard LOD |
| **碰撞与地形** | 服务端连续时间扫掠 SDF 查询（球体与 3D 胶囊光束），Rayon 多核并行、体素地形同步与反弹（`on wall_hit: reflect`）、友方穿透（`Entity.isAlliedTo`）与按弹幕单位去重擦弹 |
| **联机同步** | 按维度隔离的 `kiseki:sync`（`CustomPacketPayload`）；服务端加载的 `.kir` 符卡定义、已解析绑定（`RegisterSpell`）与施法状态（`EnterCast`）同 tick 合包自动下发——远端客户端无需安装服务端数据包 |
| **弹幕编写** | 声明式 `.dmk` DSL，支持内置数学函数、编译期列表（`...` 展开、`list.*`）、相对路径公共库（`data/<ns>/kiseki/lib/` + `use ... from "../lib/..."`）、`hsv()`、`spin`、10 种发射阵列、参数化 `shot` 与内联覆写、可组合 `behavior`（`+` / `with`）、激光 `envelope`、触发器（`on time` / `on expire` / `on every` / `homing` / `on wall_hit`）与 `/kiseki reload` / `/kiseki watch` 热重载 |

---

## 功能特性

- **19 种内置 3D 网格与光束**：`orb`、`orb_glow`、`star_5`、`diamond`、`energy_ring`、`sparkle_4`、`beam_rainbow`、`beam_laser`、`beam_solid`、`rice`、`amulet`、`butterfly`、`heart`、`crescent`、`knife`、`arrow`、`scale`、`kunai`、`oval`。方向性弹幕自动沿 3D 飞行切线对齐，并支持逐 `shot` 配置 `spin` 自旋。
- **File-as-Asset 资源包扩展**：将贴图或模型放入 `assets/<namespace>/kiseki/assets/`，即可在 `.dmk` 中直接通过 `extern { asset { <name> } }` 引用，无需写 Java 代码：
  - `<name>.png` — 朝向相机的贴图 Billboard 精灵
  - `<name>.quad.png` — 3D 世界朝向平面（如旋转魔法阵、法印）
  - `<name>.sphere.png` — 3D UV 贴图球体（如行星、伪月）
  - `<name>.obj`（可选同名 `<name>.png`）— 自定义 Wavefront 3D 网格
- **内置实体标签与碰撞策略**：自动采样 `caster`、`target`（最近非友方生物）、`ally`（`Entity.isAlliedTo(caster)`）、`living`、`player`、`hostile`，支持逐 `shot` 设置 `hit: despawn | pierce | none`。
- **NeoForge + Fabric 26.4+ 通用 JAR**：同一 JAR 内置 `META-INF/neoforge.mods.toml` 与 `fabric.mod.json`，共享同一套 Rust 内核、着色器与原生库。Fabric 端需要安装 **Fabric API**。
- **多维度与独立服务端支持**：每个 `ServerLevel` 维护独立的仿真世界、体素快照与 `kiseki:sync` 广播队列；客户端渲染隔离在 `Dist.CLIENT` / `ClientModInitializer`。
- **加载器无关的 Java API（`dev.kiseki.api.*`）**：注册弹幕、绑定自定义标签/资源/锚点/参数及订阅玩法事件均使用标准 Java Lambda；字节码内置完整 JVM `MethodParameters` 参数名与泛型 `Signature`（`Consumer<KisekiBulletHitEvent>`、`Predicate<Entity>`），在 IntelliJ IDEA / VS Code 中拥有原生级补全与类型推导。

---

## 可视化编写与示例符卡包

- **[Kiseki Studio](https://github.com/H2Sxxa/kiseki)**（[下载 Releases](https://github.com/H2Sxxa/kiseki/releases)）：配套桌面/网页 3D 编辑器，提供 `wgpu` 实时视口、时间轴拖动、`@texture` 贴图预览、`.dmk` LSP 补全/诊断与 `.world` 场景测试。
- **[示例符卡包](examples/packs/README.md)**：`examples/packs/` 下提供开箱即用的 Minecraft 26.4+ 参考数据包与资源包：
  - `examples/packs/thkaguyamod/` — 36 个东方符卡 + `magic_circle.quad.png` 资源包
  - `examples/packs/gensokyo_ontology/` — 11 个东方符卡 + `fake_lunar.png` 资源包
- **常见流程**：在 Kiseki Studio 中编辑并预览 `.dmk` → 保存至 `data/<namespace>/kiseki/patterns/` → 游戏内执行 `/reload`（或 `/kiseki reload` / `/kiseki watch on`）。

---

## 游戏内命令

将 `.dmk` 弹幕放入模组或数据包的 `data/<namespace>/kiseki/patterns/<name>.dmk`（可选将复用常量、SDF 与模板放入 `data/<namespace>/kiseki/lib/*.dmk`，通过 `use ... from "../lib/..."` 导入），执行 `/reload`（或 `/kiseki reload`）即可加载。所有 `/kiseki` 命令需要管理员权限（`gamemaster`）。

| 命令 | 说明 |
| :--- | :--- |
| `/kiseki` | 查看运行概览（活跃施法数、GPU 段数、已加载弹幕列表） |
| `/kiseki preview <pattern>` | 沿当前视角预览指定 `.dmk` 弹幕（如 `kiseki:demo`，含视觉/触发器/地形反弹，不造成实体伤害） |
| `/kiseki info [pattern]` | 查看概览或指定弹幕的 `BindingManifest`（`asset` / `tag` / `anchor` / `param` / `material` 与 `///` 文档注释） |
| `/kiseki reload` | 重新加载所有数据包中的 `data/<namespace>/kiseki/patterns/*.dmk` |
| `/kiseki watch [on \| off]` | 开关本地文件监听，实现 `.dmk` 保存即自动热重载 |
| `/kiseki config [reload \| set <key> <value>]` | 查看、重载或修改 `kiseki-server.toml` / `kiseki-client.toml` 配置 |
| `/kiseki clear` | 清除所有维度中的活跃弹幕 |

---

## Java API 概览

完整的 `.dmk` 语法、自定义绑定（`bindAsset` / `bindParam` / `bindTag` / `bindAnchor`）与事件说明见 **[docs/usage.zh.md](docs/usage.zh.md)**。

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

// 在 Item.use() 或怪物 AI 中调用（自动使用施法者维度、眼睛位置、视线朝向，并排除自伤与友伤）：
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

## 配置文件

首次启动自动生成客户端与服务端分离的两份配置：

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

## 仓库结构

| Crate | 职责 |
| :--- | :--- |
| `crates/kiseki-mc-core` | 纯 Rust 调度器（`ServerScheduler` / `ClientScheduler`）、双半径 AOI、`SyncPacket` 编解码（`ClockSync` / `RegisterSpell` / `EnterCast` / `LeaveCast` / `CastControl`）、PLL 时钟同步（无 MC/Mocha 依赖） |
| `crates/kiseki-mc-api` | 加载器无关的 API 桥接、静态 3D 网格库与实例打包器、File-as-Asset 资源注册、分离式 `kiseki-server.toml` / `kiseki-client.toml` 配置、OS 文件监听器 |
| `bindings/mc-26-4-sys` | 原版 MC 26.4、RenderPearl、Blaze3D、Brigadier、JOML 绑定（`bindings/mc-26-4.toml`），供 `src/common/` 使用 |
| `bindings/neoforge-26-4-sys` | NeoForge 26.4 加载器绑定（`bindings/neoforge-26-4.toml`），仅 `src/loader/neoforge/` 使用 |
| `bindings/fabric-26-4-sys` | Fabric Loader 与 Fabric API 26.4 绑定（`bindings/fabric-26-4.toml`），仅 `src/loader/fabric/` 使用 |
| `mods/kiseki-mc-26-4` | NeoForge + Fabric 26.4+ 通用模组：共享 `src/common/`（渲染、战斗、体素同步、资源、命令、Payload、公共 API）及隔离的 `src/loader/{neoforge,fabric}/` 入口 |
| `examples/packs` | 参考数据包与资源包（`thkaguyamod`、`gensokyo_ontology`），展示 `.dmk` 编写与 File-as-Asset 自定义贴图用法 |

---

## 从源码构建

需要 Rust `1.85+` 以及同级目录的 [`kiseki`](https://github.com/H2Sxxa/kiseki) 与 [`mocha`](https://github.com/H2Sxxa/mocha)：

```bash
# 运行核心调度与协议测试
cargo test -p kiseki-mc-core

# 构建 NeoForge + Fabric 26.4+ 通用 JAR
cd mods/kiseki-mc-26-4
../../../mocha/target/release/mocha pack --release
```

> **平台说明**：发布的通用 JAR 内置 `windows-x86_64`、`linux-x86_64`、`linux-aarch64`、`macos-aarch64`、`macos-x86_64` 多平台原生库。

## 开源协议

采用 **AGPL-3.0-or-later** 许可协议。
