//! Studio symbolic asset bindings, named spell registry (for third-party Java Modders),
//! and hot-reloadable `config/kiseki/spells/*.dmk` directory loader.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use kiseki_mc_core::{BindingKind, HostBindings, SpellAsset, SpellId};

/// Built-in Studio symbolic asset bindings matching `billboard.wgsl` / `kiseki_billboard.fsh`.
pub const STUDIO_ATLAS_BINDINGS: &[(&str, f64)] = &[
    ("orb", 0.0),
    ("orb_glow", 1.0),
    ("star_5", 2.0),
    ("diamond", 3.0),
    ("energy_ring", 4.0),
    ("sparkle_4", 5.0),
    ("beam_rainbow", 6.0),
    ("beam_laser", 7.0),
    ("beam_solid", 8.0),
    ("rice", 9.0),
    ("amulet", 10.0),
    ("butterfly", 11.0),
    ("heart", 12.0),
    ("crescent", 13.0),
];

/// Built-in Minecraft entity tags sampled automatically by `kiseki-mc`.
pub const MC_BUILTIN_TAGS: &[&str] = &["player", "caster", "hostile"];

/// Returns [`HostBindings`] populated with all 14 Kiseki Studio procedural asset atlas IDs
/// and Minecraft's built-in entity tags (`player`, `caster`, `hostile`).
pub fn studio_host_bindings() -> HostBindings {
    let mut bindings = HostBindings::new();
    for &(symbol, atlas_id) in STUDIO_ATLAS_BINDINGS {
        bindings = bindings.bind(BindingKind::Asset, symbol, atlas_id);
    }
    for &tag in MC_BUILTIN_TAGS {
        bindings = bindings.support_tag(tag);
    }
    bindings
}

/// Extracts standard `///` doc comments directly preceding symbols inside `import <kind> { ... }`
/// blocks, keyed by `(kind_str, symbol_name)`.
pub fn parse_import_doc_comments(dmk_source: &str) -> BTreeMap<(String, String), String> {
    let mut docs = BTreeMap::new();
    let mut active_kind: Option<String> = None;
    let mut pending_doc: Vec<String> = Vec::new();

    for raw_line in dmk_source.lines() {
        let line = raw_line.trim();
        if active_kind.is_none() {
            if let Some(rest) = line.strip_prefix("import ") {
                let kind_token = rest
                    .split(|c: char| c.is_whitespace() || c == '{')
                    .next()
                    .unwrap_or("")
                    .trim();
                if matches!(kind_token, "asset" | "anchor" | "material" | "param" | "tag")
                    && line.contains('{')
                {
                    active_kind = Some(kind_token.to_string());
                    pending_doc.clear();
                    if line.contains('}') {
                        active_kind = None;
                    }
                }
            }
            continue;
        }

        if let Some(doc) = line.strip_prefix("///") {
            let trimmed = doc.trim();
            if !trimmed.is_empty() {
                pending_doc.push(trimmed.to_string());
            }
            continue;
        }
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if line.contains('}') {
            active_kind = None;
            pending_doc.clear();
            continue;
        }
        if let Some(kind) = &active_kind {
            let symbol = line
                .split(|c: char| c == ',' || c == '=' || c == ':' || c.is_whitespace())
                .next()
                .unwrap_or("")
                .trim();
            if !symbol.is_empty() && !pending_doc.is_empty() {
                docs.insert((kind.clone(), symbol.to_string()), pending_doc.join(" "));
            }
            pending_doc.clear();
        }
    }
    docs
}

fn binding_kind_label(kind: BindingKind) -> &'static str {
    match kind {
        BindingKind::Asset => "asset",
        BindingKind::Anchor => "anchor",
        BindingKind::Material => "material",
        BindingKind::Parameter => "param",
    }
}

fn binding_how_to_hint(kind: &str, symbol: &str) -> String {
    match kind {
        "asset" => format!("register via KisekiApi.registerAsset(\"{symbol}\", atlasId)"),
        "anchor" => format!("bind entity/pos via CastBindings.anchorEntity(\"{symbol}\", entity)"),
        "material" => format!("bind via CastBindings.material(\"{symbol}\", matId)"),
        "param" => format!("pass scalar via CastBindings.param(\"{symbol}\", value)"),
        "tag" => format!("builtin: player/caster/hostile; custom via CastBindings.tag(\"{symbol}\")"),
        _ => String::new(),
    }
}

/// Formats a complete, self-describing 5-category binding & execution summary for `/kiseki info`.
pub fn format_spell_info(
    name: &str,
    asset: &SpellAsset,
    bindings: &HostBindings,
    docs: &BTreeMap<(String, String), String>,
) -> String {
    let tier = if asset.is_dynamic {
        "Tier-A Dynamic (triggers/color_cycle/anchor)"
    } else {
        "Tier-B GPU-Driven (zero-SimWorld)"
    };
    let check = asset.check_bindings(bindings);
    let status = if check.is_ok() { "READY" } else { "MISSING BINDS" };

    let mut lines = Vec::new();
    lines.push(format!(
        "[Kiseki] Spell '{name}' | {status} | {tier} | instances={}",
        asset.instance_count
    ));

    if asset.manifest.bindings.is_empty() && asset.manifest.required_tags.is_empty() {
        lines.push("  bindings: none (self-contained)".to_string());
        return lines.join("\n");
    }

    for entry in &asset.manifest.bindings {
        let k = binding_kind_label(entry.kind);
        let resolved = bindings.resolve(entry.kind, &entry.symbol).is_some();
        let state = if resolved {
            "OK".to_string()
        } else if !entry.required {
            match entry.default_value {
                Some(def) => format!("DEFAULT({def})"),
                None => "OPTIONAL".to_string(),
            }
        } else {
            format!("MISSING -> {}", binding_how_to_hint(k, &entry.symbol))
        };
        let doc = docs
            .get(&(k.to_string(), entry.symbol.clone()))
            .map(|d| format!(" | {d}"))
            .unwrap_or_default();
        lines.push(format!("  - {k}:{} [{}]{}", entry.symbol, state, doc));
    }

    for tag in &asset.manifest.required_tags {
        let state = if bindings.supports_tag(tag) {
            "OK (builtin)".to_string()
        } else {
            format!("MISSING -> {}", binding_how_to_hint("tag", tag))
        };
        let doc = docs
            .get(&("tag".to_string(), tag.clone()))
            .map(|d| format!(" | {d}"))
            .unwrap_or_default();
        lines.push(format!("  - tag:{} [{}]{}", tag, state, doc));
    }

    lines.join("\n")
}

/// Default directory where users and modpacks drop hot-reloadable `.dmk` spell cards.
pub fn default_spells_dir() -> PathBuf {
    PathBuf::from("config").join("kiseki").join("spells")
}

struct NamedSpellEntry {
    id: SpellId,
    instance_count: usize,
    binding_docs: BTreeMap<(String, String), String>,
}

struct NameTable {
    by_name: BTreeMap<String, NamedSpellEntry>,
    next_id: u32,
}

impl Default for NameTable {
    fn default() -> Self {
        Self {
            by_name: BTreeMap::new(),
            next_id: 100,
        }
    }
}

static NAMED_SPELLS: OnceLock<Mutex<NameTable>> = OnceLock::new();

fn name_table() -> &'static Mutex<NameTable> {
    NAMED_SPELLS.get_or_init(|| Mutex::new(NameTable::default()))
}

/// Allocates or reuses a stable [`SpellId`] for `name` and records its latest `instance_count`
/// and extracted `///` binding doc comments.
pub fn upsert_named_spell_id(
    name: &str,
    instance_count: usize,
    binding_docs: BTreeMap<(String, String), String>,
) -> SpellId {
    let Ok(mut table) = name_table().lock() else {
        return SpellId(0);
    };
    if let Some(entry) = table.by_name.get_mut(name) {
        entry.instance_count = instance_count;
        entry.binding_docs = binding_docs;
        return entry.id;
    }
    let id = SpellId(table.next_id);
    table.next_id = table.next_id.saturating_add(1);
    table.by_name.insert(
        name.to_string(),
        NamedSpellEntry {
            id,
            instance_count,
            binding_docs,
        },
    );
    id
}

/// Resolves a registered spell name to its [`SpellId`].
pub fn lookup_named_spell(name: &str) -> Option<SpellId> {
    let table = name_table().lock().ok()?;
    table.by_name.get(name).map(|e| e.id)
}

/// Looks up extracted `///` binding documentation for `name`.
pub fn lookup_spell_binding_docs(name: &str) -> BTreeMap<(String, String), String> {
    let Ok(table) = name_table().lock() else {
        return BTreeMap::new();
    };
    table
        .by_name
        .get(name)
        .map(|e| e.binding_docs.clone())
        .unwrap_or_default()
}

/// Returns a sorted snapshot of `(name, instance_count)` for all named spells.
pub fn list_named_spells() -> Vec<(String, usize)> {
    let Ok(table) = name_table().lock() else {
        return Vec::new();
    };
    table
        .by_name
        .iter()
        .map(|(name, e)| (name.clone(), e.instance_count))
        .collect()
}

/// Result summary returned by [`scan_and_load_dmk_dir`].
#[derive(Clone, Debug, Default)]
pub struct ReloadReport {
    /// Number of `.dmk` files successfully compiled and registered.
    pub loaded: usize,
    /// Per-file compile or I/O errors reported to chat/console.
    pub errors: Vec<String>,
}

/// Ensures `dir` exists, seeds `demo.dmk` if missing, and loads every `*.dmk` file via `register_fn`.
pub fn scan_and_load_dmk_dir<F>(dir: &Path, mut register_fn: F) -> ReloadReport
where
    F: FnMut(&str, &str) -> Result<usize, String>,
{
    let mut report = ReloadReport::default();
    if let Err(err) = fs::create_dir_all(dir) {
        report
            .errors
            .push(format!("failed to create {}: {err}", dir.display()));
        return report;
    }

    let demo_path = dir.join("demo.dmk");
    if !demo_path.exists() {
        let _ = fs::write(&demo_path, crate::demo::DEMO_SPELL_DMK);
    }

    let entries = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(err) => {
            report
                .errors
                .push(format!("failed to read {}: {err}", dir.display()));
            return report;
        }
    };

    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("dmk"))
        })
        .collect();
    files.sort();

    for path in files {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let source = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) => {
                report.errors.push(format!("{stem}.dmk: read error: {err}"));
                continue;
            }
        };
        match register_fn(stem, &source) {
            Ok(_) => report.loaded += 1,
            Err(err) => report.errors.push(format!("{stem}.dmk: {err}")),
        }
    }

    report
}
