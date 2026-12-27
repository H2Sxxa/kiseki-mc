//! Studio symbolic asset bindings and named pattern registry (`data/<ns>/kiseki/patterns/*.dmk`
//! + programmatic `Kiseki.pattern(...)` registration).

use std::collections::BTreeMap;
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
    ("knife", 14.0),
    ("arrow", 15.0),
    ("scale", 16.0),
    ("kunai", 17.0),
    ("oval", 18.0),
];

/// Built-in Minecraft entity tags sampled automatically by `kiseki-mc`.
pub const MC_BUILTIN_TAGS: &[&str] = &["caster", "target", "ally", "living", "player", "hostile"];

/// Deterministically maps any `import asset { <symbol> }` name to a stable `atlas_id`:
/// - Built-in Studio assets map to `0..=13`.
/// - Custom resource-pack / mod assets hash deterministically via FNV-1a into `1024..=30000`
///   so dedicated servers and clients agree on the exact ID without sharing resource packs.
pub fn deterministic_asset_id(symbol: &str) -> i16 {
    for &(name, id) in STUDIO_ATLAS_BINDINGS {
        if name == symbol {
            return id as i16;
        }
    }
    let mut hash: u32 = 0x811c_9dc5;
    for b in symbol.as_bytes() {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    1024 + (hash % 28_977) as i16
}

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
        "asset" => format!("KisekiPattern.bindAsset(\"{symbol}\", id) or Kiseki.registerMeshObj(\"{symbol}\", ...)"),
        "anchor" => format!("KisekiPattern.bindAnchor(\"{symbol}\") + Kiseki.attachAnchor(...)"),
        "material" => format!("KisekiPattern.bindMaterial(\"{symbol}\", id)"),
        "param" => format!("KisekiPattern.bindParam(\"{symbol}\", value)"),
        "tag" => format!("builtin: living/player/caster/hostile; custom: KisekiPattern.bindTag(\"{symbol}\", pred)"),
        _ => String::new(),
    }
}

/// Formats a compact, CLI-styled binding & contract summary for `/kiseki info <pattern>`.
pub fn format_spell_info(
    name: &str,
    asset: &SpellAsset,
    bindings: &HostBindings,
    docs: &BTreeMap<(String, String), String>,
) -> String {
    let mode = if asset.is_dynamic { "dynamic" } else { "static" };
    let pose = format!("{:?}", asset.pose).to_ascii_lowercase();
    let check = asset.check_bindings(bindings);
    let badge = if check.is_ok() {
        "\u{00a7}a\u{2714} READY"
    } else {
        "\u{00a7}c\u{2716} MISSING"
    };

    let mut lines = Vec::new();
    lines.push(format!(
        "\u{00a7}b\u{2726} {name} \u{00a7}8\u{2502} {badge} \u{00a7}8\u{2502} \u{00a7}7{mode} \u{00b7} pose={pose} \u{00b7} {} units",
        asset.instance_count
    ));

    if asset.manifest.bindings.is_empty() && asset.manifest.required_tags.is_empty() {
        lines.push("\u{00a7}7  bindings: none (self-contained)".to_string());
        return lines.join("\n");
    }

    for entry in &asset.manifest.bindings {
        let k = binding_kind_label(entry.kind);
        let resolved = bindings.resolve(entry.kind, &entry.symbol).is_some();
        let state = if resolved {
            "\u{00a7}a\u{2714} ok".to_string()
        } else if entry.kind == BindingKind::Parameter && entry.symbol == "seed" {
            "\u{00a7}a\u{2714} auto (cast_id)".to_string()
        } else if !entry.required {
            match entry.default_value {
                Some(def) => format!("\u{00a7}e\u{25cb} default({def})"),
                None => "\u{00a7}e\u{25cb} optional".to_string(),
            }
        } else {
            format!("\u{00a7}c\u{2716} missing \u{00a7}7-> {}", binding_how_to_hint(k, &entry.symbol))
        };
        let doc = docs
            .get(&(k.to_string(), entry.symbol.clone()))
            .map(|d| format!(" \u{00a7}8\u{2502} \u{00a7}7{d}"))
            .unwrap_or_default();
        lines.push(format!("\u{00a7}7  {k}:\u{00a7}f{} {state}{doc}", entry.symbol));
    }

    for tag in &asset.manifest.required_tags {
        let state = if bindings.supports_tag(tag) {
            "\u{00a7}a\u{2714} ok".to_string()
        } else {
            format!("\u{00a7}c\u{2716} missing \u{00a7}7-> {}", binding_how_to_hint("tag", tag))
        };
        let doc = docs
            .get(&("tag".to_string(), tag.clone()))
            .map(|d| format!(" \u{00a7}8\u{2502} \u{00a7}7{d}"))
            .unwrap_or_default();
        lines.push(format!("\u{00a7}7  tag:\u{00a7}f{tag} {state}{doc}"));
    }

    lines.join("\n")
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
