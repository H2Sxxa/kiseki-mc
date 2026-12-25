//! Zero-dependency `config/kiseki.toml` loader and default config writer.

use std::fs;
use std::path::{Path, PathBuf};

use kiseki_mc_core::{ClientRenderBudget, ServerConfig};

/// Parsed runtime settings from `config/kiseki.toml`.
#[derive(Clone, Copy, Debug)]
pub struct KisekiModConfig {
    /// Master toggle synced to `KisekiSharedState::enabled`.
    pub enabled: bool,
    /// Maximum total GPU-resident `GpuSegmentAbi` segments on the client.
    pub max_gpu_segments: usize,
    /// Extra block distance added to `R_enter` before sending `LeaveCast`.
    pub aoi_exit_hysteresis: f64,
    /// Default magic damage dealt when a bullet hits a living entity (overridable via `KisekiBulletHitEvent`).
    pub default_hit_damage: f32,
    /// Player core hitbox radius in blocks (Touhou-style small center core).
    pub player_hitbox_radius: f64,
    /// Player outer graze radius in blocks for `KisekiGrazeEvent`.
    pub player_graze_radius: f64,
    /// Whether a cast can hit its own caster entity (`false` by default).
    pub friendly_fire: bool,
}

impl Default for KisekiModConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_gpu_segments: 1_000_000,
            aoi_exit_hysteresis: 32.0,
            default_hit_damage: 2.0,
            player_hitbox_radius: 0.25,
            player_graze_radius: 0.90,
            friendly_fire: false,
        }
    }
}

impl KisekiModConfig {
    /// Builds a [`ServerConfig`] incorporating this config's AOI hysteresis.
    pub fn to_server_config(self) -> Option<ServerConfig> {
        let mut cfg = ServerConfig::minecraft_standard().ok()?;
        cfg.aoi_exit_hysteresis = self.aoi_exit_hysteresis.max(0.0);
        Some(cfg)
    }

    /// Builds a [`ClientRenderBudget`] incorporating this config's VRAM segment cap.
    pub fn to_client_budget(self) -> ClientRenderBudget {
        let mut budget = ClientRenderBudget::minecraft_standard();
        budget.max_gpu_segments = self.max_gpu_segments;
        budget.max_segments_per_cast = budget.max_segments_per_cast.min(self.max_gpu_segments);
        budget
    }
}

/// Default config file location relative to the Minecraft game directory.
pub fn default_config_path() -> PathBuf {
    PathBuf::from("config").join("kiseki.toml")
}

/// Loads `path`, creating it with commented defaults if missing.
pub fn load_or_create_config(path: &Path) -> KisekiModConfig {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, DEFAULT_CONFIG_TOML);
        return KisekiModConfig::default();
    }

    let Ok(text) = fs::read_to_string(path) else {
        return KisekiModConfig::default();
    };
    parse_config(&text)
}

fn parse_config(text: &str) -> KisekiModConfig {
    let mut cfg = KisekiModConfig::default();
    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "enabled" => {
                if let Ok(b) = val.parse::<bool>() {
                    cfg.enabled = b;
                }
            }
            "max_gpu_segments" => {
                if let Ok(n) = val.parse::<usize>() {
                    cfg.max_gpu_segments = n;
                }
            }
            "aoi_exit_hysteresis" => {
                if let Ok(h) = val.parse::<f64>()
                    && h.is_finite()
                    && h >= 0.0
                {
                    cfg.aoi_exit_hysteresis = h;
                }
            }
            "default_hit_damage" => {
                if let Ok(d) = val.parse::<f32>()
                    && d.is_finite()
                    && d >= 0.0
                {
                    cfg.default_hit_damage = d;
                }
            }
            "player_hitbox_radius" => {
                if let Ok(r) = val.parse::<f64>()
                    && r.is_finite()
                    && r > 0.0
                {
                    cfg.player_hitbox_radius = r;
                }
            }
            "player_graze_radius" => {
                if let Ok(r) = val.parse::<f64>()
                    && r.is_finite()
                    && r > 0.0
                {
                    cfg.player_graze_radius = r;
                }
            }
            "friendly_fire" => {
                if let Ok(b) = val.parse::<bool>() {
                    cfg.friendly_fire = b;
                }
            }
            _ => {}
        }
    }
    cfg
}

const DEFAULT_CONFIG_TOML: &str = r#"# Kiseki MC 26.4+ runtime configuration
enabled = true

# Client Tier-B GPU segment cap (1_000_000 segments ~= 176 MiB VRAM)
max_gpu_segments = 1000000

# Extra blocks beyond visual enter radius before sending LeaveCast
aoi_exit_hysteresis = 32.0

# Combat & collision defaults (all overridable via KisekiBulletHitEvent)
default_hit_damage = 2.0
player_hitbox_radius = 0.25
player_graze_radius = 0.90
friendly_fire = false
"#;
