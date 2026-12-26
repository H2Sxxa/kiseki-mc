# Kiseki MC

[English](README.md) | 简体中文

**面向 Minecraft 26.4+ 的下一代 3D 解析式弹幕引擎库模组** — 基于纯 Rust 连续时间弹幕内核 [Kiseki](https://github.com/H2Sxxa/kiseki)、零 Java 手写代码的 [Mocha](https://github.com/H2Sxxa/mocha) 字节码编译器，以及 Vulkan / RenderPearl 硬件实例化管线。

在 **零 MC `Entity` 对象、零 JVM GC 抖动、O(1) 联机带宽** 下，以 60–144+ FPS 流畅渲染**数万发 3D 发光弹幕、体积彩虹激光、五芒星阵与球形烟花**，并支持 **游戏内 `/kiseki reload` 热重载 `.dmk` 符卡**。

---

## 为什么选择 Kiseki MC？

| 维度 | 传统 Java 逐 tick 弹幕模组 | Kiseki MC |
| :--- | :--- | :--- |
| **运动内核** | 20 TPS 逐 tick 积分（`pos += vel * dt`），每颗子弹一个 Java 堆对象 | Rust 不可变闭式 `f64` 轨迹按需 `O(1)` 求值；144/240Hz 高刷丝滑无折线，天然同步 ESC 暂停与 `/tick freeze` |
| **客户端渲染** | 每帧 CPU 逐弹幕拼顶点（`BufferBuilder`） | **Vulkan/RenderPearl 硬件实例化**：10 种高模 3D 弹幕网格常驻静态 VRAM，每帧仅上传 `48 B/实例`，3-Pass（核心 + 菲涅尔外壳 + 泛光）着色器 + 远距 Billboard LOD |
| **碰撞与地形** | 离散 20 TPS AABB 检测（高速弹幕与激光易穿模漏判） | **连续时间扫掠 SDF 碰撞**（球体 + 3D 胶囊激光），Rayon 多核并行、懒加载 `SimulationWorld`、实时体素方块同步、按单位去重擦弹 |
| **多人联机同步** | 逐弹幕下发生成/更新包（齐射瞬时数百 KB ~ MB） | **`kiseki:sync` 通道 O(1) ~50 字节 `EnterCast`**，客户端按维度确定性还原整张符卡 |
| **符卡创作** | 硬编码 Java `tick()`，改参数需重编译重进游戏 | 声明式 `.dmk` DSL（内置数学函数、`hsv()`、10 种 3D 阵列、`wave()` 波形糖、`envelope` 激光包络），**`/kiseki reload` 实时热重载** |

---

## 核心特性

- **10 种 3D 雕刻弹幕网格 + 体积光束**：`orb`、`orb_glow`、`star_5`、`diamond`、`energy_ring`、`sparkle_4`、`beam_rainbow`、`beam_laser`、`beam_solid`、`rice`、`amulet`、`butterfly`、`heart`、`crescent`，方向性弹幕自动沿 3D 瞬时速度切线对齐。
- **弹幕碰撞策略（`hit: despawn | pierce | none`）**：激光默认穿透不消弹，蓄力光环/预警线跳过碰撞零开销，普通弹幕命中实体或实心墙体自动消弹。
- **NeoForge + Fabric 26.4 单包双端通用 JAR**：同一个通用 JAR 同时内置 `META-INF/neoforge.mods.toml` 与 `fabric.mod.json`，共享同一套 Rust 内核、3D 着色器与 5 平台原生库，无需分加载器下载。
- **原生多维度与独立服务端隔离**：每个 `ServerLevel`（主世界、下界、末地及任意模组维度）独立运行仿真、体素快照与维度广播；渲染事件严格隔离在 `Dist.CLIENT` / `ClientModInitializer`，独立服务端安全加载。
- **跨加载器 Java Modder API（`dev.kiseki.api.*`）**：无需依赖 NeoForge/Fabric API，用标准 Java Lambda 即可施法并监听全部 5 个玩法事件。

---

## 使用 Kiseki Studio 可视化创作 `.dmk`

写复杂的 3D 弹幕不用盲调坐标 — 推荐搭配官方独立可视化工作台 **[Kiseki Studio](https://github.com/H2Sxxa/kiseki)**（内置实时 3D `wgpu` 预览视口、时间轴拖拽、`.dmk` LSP 智能补全与实时报错、`.world` 场景测试）：

- **仓库与源码**：[https://github.com/H2Sxxa/kiseki](https://github.com/H2Sxxa/kiseki)（`studio/`）
- **下载 / Releases**：[https://github.com/H2Sxxa/kiseki/releases](https://github.com/H2Sxxa/kiseki/releases)
- **推荐工作流**：在 Kiseki Studio 里实时调好 `.dmk` 弹幕 → 保存到 `config/kiseki/spells/` → 游戏内执行 `/kiseki reload` 秒级热重载！

---

## 游戏内命令

将任意 `.dmk` 符卡放入 `config/kiseki/spells/` 并执行 `/kiseki reload` 即可热加载生效：

| 命令 | 说明 |
| :--- | :--- |
| `/kiseki demo` | 沿当前准星方向释放内置 3D 演示符卡 |
| `/kiseki cast <name>` | 沿玩家当前视角（yaw / pitch）释放指定 `.dmk` 符卡 |
| `/kiseki info <name>` | 查看符卡的 `BindingManifest` 契约（资源、标签、锚点、`///` 文档注释） |
| `/kiseki reload` | 从 `config/kiseki/spells/` 热重载所有 `.dmk` 符卡 |
| `/kiseki list` | 列出所有已注册符卡名称与实例规模 |
| `/kiseki status` | 查看活跃符卡数、GPU 段数与世界体素 epoch |
| `/kiseki clear` | 清除所有维度的活跃符卡 |

---

## Java Modder 快速接入

> 完整的 `.dmk` 语法、自定义绑定（`bindAsset`/`bindParam`/`bindTag`）与事件参考见 **[docs/usage.zh.md](docs/usage.zh.md)**。

### 1. 一体化声明、绑定与施放（`dev.kiseki.api.Kiseki`）

武器、子机子弹或 Boss 符卡的 `.dmk` 源码、伤害、自定义绑定和专属事件回调可以聚合在一处：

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

// 在 Item.use() 或怪物 AI 里一行发射（自动取维度、眼睛坐标、视线朝向与施法者自伤豁免）：
FROST_BOLT.cast(player);
```

### 2. 全局事件总线（`dev.kiseki.api.event.KisekiEvents`）

护盾、擦弹计分、反弹幕结界等跨模组逻辑可直接订阅全局总线；所有事件均暴露强类型 `getLevel()`、`getCaster()`、`getTarget()`、`getPlayer()` 与 `getPatternName()`：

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

## 架构分层

| Crate | 职责 |
| :--- | :--- |
| `crates/kiseki-mc-core` | 纯 Rust 调度器（`ServerScheduler` / `ClientScheduler`）、双半径 AOI、`SyncPacket` 二进制协议、PLL 时钟同步（零 MC/Mocha 依赖） |
| `crates/kiseki-mc-api` | 跨加载器公共 Java API（`KisekiApi` / `KisekiEvents`）、静态 3D 网格库与实例化打包器、`.dmk` 磁盘热加载、`config/kiseki.toml` |
| `bindings/mc-26-4-sys` | 纯原版 MC 26.4 + RenderPearl + Blaze3D + Brigadier + JOML 绑定（`bindings/mc-26-4.toml`），仅由 `src/common/` 消费 |
| `bindings/neoforge-26-4-sys` | 纯 NeoForge 26.4 + FML + Bus 绑定（`bindings/neoforge-26-4.toml`），仅由 `src/loader/neoforge/` 消费 |
| `bindings/fabric-26-4-sys` | 纯 Fabric Loader + Fabric API 26.4 绑定（`bindings/fabric-26-4.toml`），仅由 `src/loader/fabric/` 消费 |
| `mods/kiseki-mc-26-4` | NeoForge + Fabric 26.4 通用 JAR：加载器无关的 `src/common/`（RenderPearl 3-Pass 渲染、战斗、体素同步、命令、Payload）+ 隔离的 `src/loader/{neoforge,fabric}/` 适配层 |

---

## 从源码构建

需要 Rust `1.85+` 以及同级目录的 [`kiseki`](https://github.com/H2Sxxa/kiseki) 与 [`mocha`](https://github.com/H2Sxxa/mocha)：

```bash
# 运行核心调度与协议测试
cargo test -p kiseki-mc-core

# 打包 NeoForge + Fabric 26.4 通用 JAR（包含原生动态库 + JVM 字节码 + 着色器）
../mocha/target/release/mocha pack mods/kiseki-mc-26-4 --release
```

## 开源协议

采用 **MIT** 或 **Apache-2.0** 双许可协议。
