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

/// Known keys in `config/kiseki.toml` (used for CLI validation and Tab completion).
pub const CONFIG_KEYS: &[&str] = &[
    "enabled",
    "max_gpu_segments",
    "aoi_exit_hysteresis",
    "default_hit_damage",
    "player_hitbox_radius",
    "player_graze_radius",
    "friendly_fire",
];

/// Writes `cfg` to `path` in cleanly commented TOML format.
pub fn save_config(path: &Path, cfg: KisekiModConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create config dir: {e}"))?;
    }
    let body = format!(
        "# Kiseki MC 26.4+ runtime configuration\n\
         enabled = {}\n\n\
         # Client Tier-B GPU segment cap (1_000_000 segments ~= 176 MiB VRAM)\n\
         max_gpu_segments = {}\n\n\
         # Extra blocks beyond visual enter radius before sending LeaveCast\n\
         aoi_exit_hysteresis = {}\n\n\
         # Combat & collision defaults (all overridable via KisekiBulletHitEvent)\n\
         default_hit_damage = {}\n\
         player_hitbox_radius = {}\n\
         player_graze_radius = {}\n\
         friendly_fire = {}\n",
        cfg.enabled,
        cfg.max_gpu_segments,
        cfg.aoi_exit_hysteresis,
        cfg.default_hit_damage,
        cfg.player_hitbox_radius,
        cfg.player_graze_radius,
        cfg.friendly_fire,
    );
    fs::write(path, body).map_err(|e| format!("failed to write {}: {e}", path.display()))
}

/// Validates and updates a single key in `cfg`, returning the normalized value string.
pub fn set_config_key(cfg: &mut KisekiModConfig, key: &str, value: &str) -> Result<String, String> {
    let val = value.trim();
    match key.trim() {
        "enabled" => {
            let b = val
                .parse::<bool>()
                .map_err(|_| "expected 'true' or 'false'".to_string())?;
            cfg.enabled = b;
            Ok(b.to_string())
        }
        "max_gpu_segments" => {
            let n = val
                .parse::<usize>()
                .map_err(|_| "expected positive integer".to_string())?;
            if n < 1024 {
                return Err("must be >= 1024".to_string());
            }
            cfg.max_gpu_segments = n;
            Ok(n.to_string())
        }
        "aoi_exit_hysteresis" => {
            let h = val
                .parse::<f64>()
                .map_err(|_| "expected number >= 0".to_string())?;
            if !h.is_finite() || h < 0.0 {
                return Err("must be finite and >= 0".to_string());
            }
            cfg.aoi_exit_hysteresis = h;
            Ok(format!("{h:.1}"))
        }
        "default_hit_damage" => {
            let d = val
                .parse::<f32>()
                .map_err(|_| "expected number >= 0".to_string())?;
            if !d.is_finite() || d < 0.0 {
                return Err("must be finite and >= 0".to_string());
            }
            cfg.default_hit_damage = d;
            Ok(format!("{d:.2}"))
        }
        "player_hitbox_radius" => {
            let r = val
                .parse::<f64>()
                .map_err(|_| "expected number > 0".to_string())?;
            if !r.is_finite() || r <= 0.0 {
                return Err("must be finite and > 0".to_string());
            }
            cfg.player_hitbox_radius = r;
            Ok(format!("{r:.3}"))
        }
        "player_graze_radius" => {
            let r = val
                .parse::<f64>()
                .map_err(|_| "expected number > 0".to_string())?;
            if !r.is_finite() || r <= 0.0 {
                return Err("must be finite and > 0".to_string());
            }
            cfg.player_graze_radius = r;
            Ok(format!("{r:.3}"))
        }
        "friendly_fire" => {
            let b = val
                .parse::<bool>()
                .map_err(|_| "expected 'true' or 'false'".to_string())?;
            cfg.friendly_fire = b;
            Ok(b.to_string())
        }
        other => Err(format!(
            "unknown key '{other}' (valid: {})",
            CONFIG_KEYS.join(", ")
        )),
    }
}

/// Formats `cfg` as a compact CLI listing for `/kiseki config`.
pub fn format_config_summary(cfg: KisekiModConfig) -> String {
    format!(
        "\u{00a7}b\u{2726} kiseki config \u{00a7}8\u{2502} \u{00a7}7config/kiseki.toml\n\
         \u{00a7}7  enabled              \u{00a7}8= \u{00a7}f{}\n\
         \u{00a7}7  default_hit_damage   \u{00a7}8= \u{00a7}e{:.2}\n\
         \u{00a7}7  player_hitbox_radius \u{00a7}8= \u{00a7}e{:.3}\n\
         \u{00a7}7  player_graze_radius  \u{00a7}8= \u{00a7}e{:.3}\n\
         \u{00a7}7  friendly_fire        \u{00a7}8= \u{00a7}f{}\n\
         \u{00a7}7  max_gpu_segments     \u{00a7}8= \u{00a7}e{}\n\
         \u{00a7}7  aoi_exit_hysteresis  \u{00a7}8= \u{00a7}e{:.1}",
        cfg.enabled,
        cfg.default_hit_damage,
        cfg.player_hitbox_radius,
        cfg.player_graze_radius,
        cfg.friendly_fire,
        cfg.max_gpu_segments,
        cfg.aoi_exit_hysteresis,
    )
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
