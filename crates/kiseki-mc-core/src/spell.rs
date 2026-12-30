//! Content-addressed `.kir` spell registry with precomputed `O(ops)` bounds and lifetime metadata.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use kiseki_core::{BindingKind, HostBindings};
use kiseki_dsl::{
    CompileBudget, MemoryModuleResolver, compile_dmk_to_kir, compile_dmk_to_kir_with_params,
    compile_dmk_to_kir_with_resolver,
};
use kiseki_ir::{Aabb3, BindingManifest, CURRENT_SCHEMA_VERSION, KirProgram, PoseMode, Vec3};

use crate::error::BridgeError;
use crate::protocol::CastId;

/// Compact numeric identifier for a registered `.kir` spell shared by server and clients.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SpellId(pub u32);

/// Complete 5-category binding validation report (`asset`, `anchor`, `material`, `param`, `tag`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestCheckReport {
    /// Required `asset` symbols missing from host bindings.
    pub missing_assets: Vec<String>,
    /// Required `anchor` symbols missing from host bindings.
    pub missing_anchors: Vec<String>,
    /// Required `material` symbols missing from host bindings.
    pub missing_materials: Vec<String>,
    /// Required `param` symbols (without defaults) missing from host bindings.
    pub missing_params: Vec<String>,
    /// Required entity `tag` symbols unsupported by the host snapshot pipeline.
    pub missing_tags: Vec<String>,
}

impl ManifestCheckReport {
    /// Returns `true` when every required binding across all 5 categories is satisfied.
    pub fn is_ok(&self) -> bool {
        self.missing_assets.is_empty()
            && self.missing_anchors.is_empty()
            && self.missing_materials.is_empty()
            && self.missing_params.is_empty()
            && self.missing_tags.is_empty()
    }

    /// Formats a concise multi-category summary (e.g. `anchor:[boss], param:[speed], tag:[enemy]`).
    pub fn missing_summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.missing_assets.is_empty() {
            parts.push(format!("asset:[{}]", self.missing_assets.join(", ")));
        }
        if !self.missing_anchors.is_empty() {
            parts.push(format!("anchor:[{}]", self.missing_anchors.join(", ")));
        }
        if !self.missing_materials.is_empty() {
            parts.push(format!("material:[{}]", self.missing_materials.join(", ")));
        }
        if !self.missing_params.is_empty() {
            parts.push(format!("param:[{}]", self.missing_params.join(", ")));
        }
        if !self.missing_tags.is_empty() {
            parts.push(format!("tag:[{}]", self.missing_tags.join(", ")));
        }
        parts.join(", ")
    }
}

/// Immutable registered `.kir` spell asset with precomputed `O(ops)` scheduling metadata.
#[derive(Clone, Debug)]
pub struct SpellAsset {
    /// Stable spell identifier.
    pub id: SpellId,
    /// Validated `.kir` bytecode payload (compiled with default parameters).
    pub kir_bytes: Arc<[u8]>,
    /// Optional original `.dmk` source retained when the pattern declares `import param` symbols
    /// so each cast can specialize deterministically with host params / `seed = cast_id`.
    pub dmk_source: Option<Arc<str>>,
    /// Logical `.dmk` path used when re-specializing parameterized patterns that use `use ... from`.
    pub dmk_path: Option<Arc<str>>,
    /// Snapshot of in-memory `.dmk` library modules for re-specializing parameterized patterns.
    pub resolver: Option<Arc<MemoryModuleResolver>>,
    /// Exact total expanded instance count.
    pub instance_count: usize,
    /// Estimated maximum natural end time in local spell seconds.
    pub max_end_time: f64,
    /// Conservative local-space bounding box (`None` if empty or unbounded).
    pub local_bounds: Option<Aabb3>,
    /// Static 5-category binding contract (`asset`, `anchor`, `material`, `param`, `tag`).
    pub manifest: BindingManifest,
    /// Pattern-level host orientation policy (`look`, `horizontal`, or `world`).
    pub pose: PoseMode,
    /// `true` if the spell uses dynamic features (`triggers`, `burst_ops`, `color_cycle`, or `anchor`).
    pub is_dynamic: bool,
    /// `true` if the spell declares any `import param` / `import parameter` symbols.
    pub has_params: bool,
}

impl SpellAsset {
    /// Validates all 5 binding categories in `self.manifest` against `bindings`, reporting
    /// every missing item in one pass instead of failing on the first miss.
    pub fn check_bindings(&self, bindings: &HostBindings) -> ManifestCheckReport {
        let mut report = ManifestCheckReport::default();
        for entry in &self.manifest.bindings {
            if !entry.required && entry.default_value.is_some() {
                continue;
            }
            if entry.kind == BindingKind::Parameter && entry.symbol == "seed" {
                continue;
            }
            if bindings.resolve(entry.kind, &entry.symbol).is_none() {
                match entry.kind {
                    BindingKind::Asset => report.missing_assets.push(entry.symbol.clone()),
                    BindingKind::Anchor => report.missing_anchors.push(entry.symbol.clone()),
                    BindingKind::Material => report.missing_materials.push(entry.symbol.clone()),
                    BindingKind::Parameter => report.missing_params.push(entry.symbol.clone()),
                }
            }
        }
        for tag in &self.manifest.required_tags {
            if !bindings.supports_tag(tag) {
                report.missing_tags.push(tag.clone());
            }
        }
        report
    }

    /// Resolves the `.kir` bytecode for a specific `cast_id` and `bindings`.
    ///
    /// Fast-paths to zero-copy borrowed `self.kir_bytes` when the pattern declares no `import param`.
    /// When `import param` symbols are present, specializes the `.dmk` source deterministically using
    /// host-bound values and auto-injecting `seed = cast_id` when `"seed"` is not explicitly bound.
    pub fn resolve_kir_for_cast(
        &self,
        cast_id: CastId,
        bindings: &HostBindings,
    ) -> Result<Cow<'_, [u8]>, BridgeError> {
        if !self.has_params {
            return Ok(Cow::Borrowed(&self.kir_bytes));
        }
        let Some(src) = self.dmk_source.as_deref() else {
            return Ok(Cow::Borrowed(&self.kir_bytes));
        };
        let mut params = HashMap::new();
        for entry in &self.manifest.bindings {
            if entry.kind != BindingKind::Parameter {
                continue;
            }
            if let Some(v) = bindings.resolve(BindingKind::Parameter, &entry.symbol) {
                params.insert(entry.symbol.clone(), v);
            } else if entry.symbol == "seed" {
                params.insert(entry.symbol.clone(), cast_id.0 as f64);
            } else if let Some(def) = entry.default_value {
                params.insert(entry.symbol.clone(), def);
            }
        }
        let specialized = match (self.dmk_path.as_deref(), self.resolver.as_deref()) {
            (Some(path), Some(resolver)) => compile_dmk_to_kir_with_resolver(
                src,
                path,
                CompileBudget::default(),
                &params,
                resolver,
            )?,
            _ => compile_dmk_to_kir_with_params(src, CompileBudget::default(), &params)?,
        };
        Ok(Cow::Owned(specialized))
    }

    /// Returns the conservative world-space bounding box when cast at `origin` with orientation
    /// `(yaw_rad, pitch_rad)`.
    pub fn world_bounds_at_pose(&self, origin: Vec3, yaw_rad: f64, pitch_rad: f64) -> Option<Aabb3> {
        let local = self.local_bounds?;
        if yaw_rad.abs() <= 1e-12 && pitch_rad.abs() <= 1e-12 {
            return Aabb3::new(local.min() + origin, local.max() + origin).ok();
        }
        let lo = local.min();
        let hi = local.max();
        let (sp, cp) = pitch_rad.sin_cos();
        let (sy, cy) = yaw_rad.sin_cos();
        let mut min_v = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut max_v = Vec3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for &cx in &[lo.x, hi.x] {
            for &cy_c in &[lo.y, hi.y] {
                for &cz in &[lo.z, hi.z] {
                    // Pitch around +Z then yaw around +Y (matching kiseki-core `FixedPose`)
                    let px = cx * cp - cy_c * sp;
                    let py = cx * sp + cy_c * cp;
                    let pz = cz;
                    let rx = px * cy + pz * sy + origin.x;
                    let ry = py + origin.y;
                    let rz = -px * sy + pz * cy + origin.z;
                    min_v = Vec3::new(min_v.x.min(rx), min_v.y.min(ry), min_v.z.min(rz));
                    max_v = Vec3::new(max_v.x.max(rx), max_v.y.max(ry), max_v.z.max(rz));
                }
            }
        }
        Aabb3::new(min_v, max_v).ok()
    }

    /// Returns the conservative world-space bounding box when cast at `origin` with zero rotation.
    pub fn world_bounds_at(&self, origin: Vec3) -> Option<Aabb3> {
        self.world_bounds_at_pose(origin, 0.0, 0.0)
    }
}

/// Shared registry of validated `.kir` spells indexed by [`SpellId`].
#[derive(Clone, Debug, Default)]
pub struct SpellRegistry {
    spells: HashMap<SpellId, SpellAsset>,
}

impl SpellRegistry {
    /// Creates an empty spell registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Validates `.kir` bytecode atomically, computes `O(ops)` metadata without creating a
    /// `SimulationWorld`, and registers it under `id`.
    pub fn register_kir(&mut self, id: SpellId, kir_bytes: Vec<u8>) -> Result<&SpellAsset, BridgeError> {
        self.register_kir_with_source(id, kir_bytes, None)
    }

    /// Validates `.kir` bytecode atomically and registers it under `id` with optional `.dmk`
    /// source retained for parameterized casts (`import param`).
    ///
    /// If `id` is already registered with the same `dmk_source` and a local module resolver
    /// (e.g., from a datapack reload prior to receiving `SyncPacket::RegisterSpell`), preserves
    /// the existing `(dmk_path, resolver)` so relative `use ... from "../lib/..."` imports keep
    /// resolving on subsequent casts.
    pub fn register_kir_with_source(
        &mut self,
        id: SpellId,
        kir_bytes: Vec<u8>,
        dmk_source: Option<&str>,
    ) -> Result<&SpellAsset, BridgeError> {
        let preserved = self.spells.get(&id).and_then(|existing| {
            if existing.dmk_source.as_deref() == dmk_source
                && existing.dmk_path.is_some()
                && existing.resolver.is_some()
            {
                Some((existing.dmk_path.clone(), existing.resolver.clone()))
            } else {
                None
            }
        });
        let (dmk_path, resolver) = match preserved {
            Some((path, res)) => (path, res),
            None => (None, None),
        };
        self.register_kir_with_module(id, kir_bytes, dmk_source, dmk_path.as_deref(), resolver)
    }

    fn register_kir_with_module(
        &mut self,
        id: SpellId,
        kir_bytes: Vec<u8>,
        dmk_source: Option<&str>,
        dmk_path: Option<&str>,
        resolver: Option<Arc<MemoryModuleResolver>>,
    ) -> Result<&SpellAsset, BridgeError> {
        let program = KirProgram::decode(&kir_bytes, CURRENT_SCHEMA_VERSION)?;
        let instance_count = program.total_instance_count()?;
        let max_end_time = program.estimated_max_end_time();
        let local_bounds = program.estimated_spatial_bounds()?;
        let is_dynamic = !program.burst_ops.is_empty()
            || program.templates.iter().any(|tpl| {
                tpl.anchor_symbol.is_some()
                    || tpl.color_cycle.is_some()
                    || !tpl.triggers.is_empty()
            });
        let has_params = program
            .manifest
            .bindings
            .iter()
            .any(|b| b.kind == BindingKind::Parameter);

        let asset = SpellAsset {
            id,
            kir_bytes: Arc::from(kir_bytes),
            dmk_source: if has_params {
                dmk_source.map(Arc::from)
            } else {
                None
            },
            dmk_path: if has_params {
                dmk_path.map(Arc::from)
            } else {
                None
            },
            resolver: if has_params { resolver } else { None },
            instance_count,
            max_end_time,
            local_bounds,
            manifest: program.manifest,
            pose: program.pose,
            is_dynamic,
            has_params,
        };
        self.spells.insert(id, asset);
        self.get(id)
    }

    /// Compiles `.dmk` source text into `.kir` bytecode and registers it under `id`.
    pub fn register_dmk(&mut self, id: SpellId, dmk_source: &str) -> Result<&SpellAsset, BridgeError> {
        let kir = compile_dmk_to_kir(dmk_source)?;
        self.register_kir_with_source(id, kir, Some(dmk_source))
    }

    /// Compiles `.dmk` source text with relative `use ... from "./..."` module resolution and
    /// registers it under `id`.
    pub fn register_dmk_with_resolver(
        &mut self,
        id: SpellId,
        dmk_source: &str,
        current_path: &str,
        resolver: Arc<MemoryModuleResolver>,
    ) -> Result<&SpellAsset, BridgeError> {
        let empty = HashMap::new();
        let kir = compile_dmk_to_kir_with_resolver(
            dmk_source,
            current_path,
            CompileBudget::default(),
            &empty,
            resolver.as_ref(),
        )?;
        self.register_kir_with_module(
            id,
            kir,
            Some(dmk_source),
            Some(current_path),
            Some(resolver),
        )
    }

    /// Looks up a registered spell asset by `id`.
    pub fn get(&self, id: SpellId) -> Result<&SpellAsset, BridgeError> {
        self.spells
            .get(&id)
            .ok_or(BridgeError::SpellNotRegistered(id.0))
    }

    /// Returns the number of registered spells.
    pub fn len(&self) -> usize {
        self.spells.len()
    }

    /// Returns `true` if no spells are registered.
    pub fn is_empty(&self) -> bool {
        self.spells.is_empty()
    }
}
