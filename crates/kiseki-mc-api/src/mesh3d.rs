//! Hardware-instanced dual-shell 3D procedural bullet mesh library & per-frame instance packer
//! (THKaguyaMod x DanmakuCore style) for MC 26.4 RenderPearl.
//!
//! Architecture (100x lower CPU & PCIe bandwidth than CPU vertex expansion):
//! - **Static VRAM Mesh Library** (Binding 0, `stepRate = 0`, `24 B/vertex`, `IndexType.INT`):
//!   All 10 procedural 3D meshes (`Sphere`, `Star5`, `Diamond`, `Rice`, `Amulet`, `Butterfly`,
//!   `Heart`, `Crescent`, `Torus`, `Capsule`) are uploaded ONCE at startup.
//! - **Per-Frame Instance Buffer** (Binding 1, `stepRate = 1`, `48 B/instance`):
//!   - `location = 2` `InstPosScale` (`RGBA32_FLOAT`, 16B): camera-rel `xyz`, `w = radius` (or `tube_r`)
//!   - `location = 3` `InstDirSpin`  (`RGBA32_FLOAT`, 16B): flight `dir` (or `half_axis`), `w = spin` (or `half_len`)
//!   - `location = 4` `InstColor`    (`RGBA8_UNORM`,   4B): bullet RGBA8
//!   - `location = 5` `InstMeta`     (`RGB32_FLOAT`,  12B): `x = core_scale`, `y = shell_scale`, `z = style_tag`
//! - One single instance buffer drives BOTH Pass 1 (`kiseki_mesh_core`) and Pass 2 (`kiseki_mesh_shell`),
//!   bucketed by [`MeshKind`] into at most 10 `drawIndexed` calls per pass!

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use kiseki_mc_core::{CameraSnapshot, ClientScheduler, ExportInstanceAbi};

use crate::billboard::{
    BYTES_PER_BILLBOARD, MAX_TRANSIENT_BILLBOARDS, VERTICES_PER_BILLBOARD, write_instance_billboard,
};

/// Byte size of one static mesh vertex (`pos: [f32; 3]` + `normal: [f32; 3]` + `uv: [f32; 2]` = `32` bytes).
pub const STATIC_VERTEX_BYTES: usize = 32;

/// Byte size of one per-instance bullet record (`16 + 16 + 4 + 12 = 48` bytes).
pub const INSTANCE_BYTES: usize = 48;

/// Maximum 3D instanced bullets per frame (`65,536` => `3.0 MiB` transient upload).
pub const MAX_INSTANCES: usize = 65_536;

/// Distance threshold (in blocks) where 3D instanced meshes transition to distant billboards.
pub const MESH_LOD_DISTANCE: f32 = 160.0;

/// Maximum render distance (in blocks).
const MAX_RENDER_DISTANCE: f32 = 256.0;

// Style tags passed in `InstMeta.z`:
const STYLE_STANDARD: f32 = 0.0; // Classic THKaguya jewel Fresnel dual-shell
const STYLE_KNIFE: f32 = 0.08; // Touhou Sakuya knife (colored hilt/crossguard + pure silver blade)
const STYLE_ORB_GLOW: f32 = 0.25; // Soft luminous light orb (光玉・大玉)
const STYLE_AMULET: f32 = 0.50; // Amulet / Ofuda talisman card (札弾)
const STYLE_BUTTERFLY: f32 = 0.60; // Touhou butterfly (white core + colored ring + luminous wings)
const STYLE_TELEGRAPH_LASER: f32 = 0.68; // Pulsing thin telegraph warning line (预告线)
const STYLE_LASER: f32 = 0.80; // Active volumetric 3D laser capsule
const STYLE_RAINBOW_LASER: f32 = 0.95; // Animated rainbow Master Spark capsule

/// Catalog of static indexed 3D bullet meshes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshKind {
    Sphere = 0,
    Star5 = 1,
    Diamond = 2,
    Rice = 3,
    Amulet = 4,
    Butterfly = 5,
    Heart = 6,
    Crescent = 7,
    Torus = 8,
    Capsule = 9,
    Knife = 10,
    Arrow = 11,
    Scale = 12,
    Kunai = 13,
    Oval = 14,
    Quad = 15,
}

impl MeshKind {
    pub const COUNT: usize = 16;

    #[inline]
    pub const fn from_atlas(atlas_id: i16) -> Option<Self> {
        match atlas_id {
            0 | 1 => Some(Self::Sphere),
            2 => Some(Self::Star5),
            3 | 5 => Some(Self::Diamond),
            4 => Some(Self::Torus),
            9 => Some(Self::Rice),
            10 => Some(Self::Amulet),
            11 => Some(Self::Butterfly),
            12 => Some(Self::Heart),
            13 => Some(Self::Crescent),
            14 => Some(Self::Knife),
            15 => Some(Self::Arrow),
            16 => Some(Self::Scale),
            17 => Some(Self::Kunai),
            18 => Some(Self::Oval),
            _ => None,
        }
    }
}

/// Index range of one procedural mesh inside the combined static VRAM index buffer.
#[derive(Clone, Copy, Debug, Default)]
pub struct MeshIndexRange {
    pub first_index: u32,
    pub index_count: u32,
}

/// Custom visual material overrides for any built-in (`0..15`) or custom (`>= 16`) `atlas_id`.
#[derive(Clone, Copy, Debug)]
pub struct CustomMaterialSpec {
    pub core_scale: f32,
    pub shell_scale: f32,
    pub style: f32,
    pub spin_rate: f32,
}

/// Combined static + dynamically registered 3D mesh vertex & index buffers.
/// `epoch` increments whenever a custom mesh is registered so the client renderer re-uploads VRAM.
pub struct DynamicMeshLibrary {
    pub epoch: u64,
    pub vertex_bytes: Vec<u8>,
    pub index_bytes: Vec<u8>,
    pub vertex_count: u32,
    pub ranges: Vec<MeshIndexRange>,
    /// Maps custom `atlas_id >= 16` to `(mesh_slot_index, directional)`.
    pub custom_atlas_map: HashMap<i16, (usize, bool)>,
    pub next_custom_atlas_id: i16,
    /// Optional per-`atlas_id` material overrides (`core_scale`, `shell_scale`, `style`, `spin_rate`).
    pub custom_materials: HashMap<i16, CustomMaterialSpec>,
    /// Optional per-`atlas_id` custom textured/shader pass index into JVM `KisekiRenderBridge::CUSTOM_SHADERS`.
    pub custom_pass_by_atlas: HashMap<i16, i32>,
}

static MESH_LIB: OnceLock<Mutex<DynamicMeshLibrary>> = OnceLock::new();

fn mesh_library_lock() -> &'static Mutex<DynamicMeshLibrary> {
    MESH_LIB.get_or_init(|| Mutex::new(build_initial_mesh_library()))
}

/// Returns the current mesh library revision epoch (bumps when custom meshes are registered).
pub fn mesh_library_epoch() -> u64 {
    mesh_library_lock()
        .lock()
        .map(|l| l.epoch)
        .unwrap_or(1)
}

/// Runs `f` with a shared reference to the combined mesh library.
pub fn with_mesh_library<R>(f: impl FnOnce(&DynamicMeshLibrary) -> R) -> Option<R> {
    let guard = mesh_library_lock().lock().ok()?;
    Some(f(&guard))
}

/// Parses a Wavefront `.obj` string (`v`, `vn`, `f` with triangles/quads/n-gons) and registers it
/// at an explicit `atlas_id` (used by deterministic File-as-Asset resource-pack loading).
pub fn register_custom_mesh_obj_at(
    atlas_id: i16,
    obj_source: &str,
    directional: bool,
) -> Result<i16, String> {
    let (verts, indices) = parse_obj_mesh(obj_source)?;
    let mut lib = mesh_library_lock()
        .lock()
        .map_err(|_| "mesh library lock poisoned".to_string())?;
    let base_vertex = lib.vertex_count;
    let first_index = (lib.index_bytes.len() / 4) as u32;
    for (v, uv) in &verts {
        for c in v.pos {
            lib.vertex_bytes.extend_from_slice(&c.to_le_bytes());
        }
        for c in v.normal {
            lib.vertex_bytes.extend_from_slice(&c.to_le_bytes());
        }
        for c in *uv {
            lib.vertex_bytes.extend_from_slice(&c.to_le_bytes());
        }
    }
    for &idx in &indices {
        lib.index_bytes
            .extend_from_slice(&(base_vertex + idx).to_le_bytes());
    }
    lib.vertex_count = lib.vertex_count.saturating_add(verts.len() as u32);
    let slot = lib.ranges.len();
    lib.ranges.push(MeshIndexRange {
        first_index,
        index_count: indices.len() as u32,
    });
    lib.custom_atlas_map.insert(atlas_id, (slot, directional));
    lib.epoch = lib.epoch.saturating_add(1);
    Ok(atlas_id)
}

/// Ensures `atlas_id` has a mesh entry (defaulting to a built-in [`MeshKind`] when no custom
/// `.obj` was registered for it, e.g. for texture-only `*.png` resource-pack assets).
/// Returns `true` if the fallback mesh was inserted (i.e. no `.obj` was already bound).
pub fn bind_builtin_mesh_if_missing(atlas_id: i16, kind: MeshKind, directional: bool) -> bool {
    if let Ok(mut lib) = mesh_library_lock().lock()
        && !lib.custom_atlas_map.contains_key(&atlas_id)
    {
        lib.custom_atlas_map
            .insert(atlas_id, (kind as usize, directional));
        return true;
    }
    false
}

/// Parses a Wavefront `.obj` string (`v`, `vn`, `f` with triangles/quads/n-gons) and registers it
/// as a hardware-instanced 3D bullet mesh, returning its allocated `atlas_id >= 16`.
pub fn register_custom_mesh_obj(obj_source: &str, directional: bool) -> Result<i16, String> {
    let atlas_id = {
        let mut lib = mesh_library_lock()
            .lock()
            .map_err(|_| "mesh library lock poisoned".to_string())?;
        let id = lib.next_custom_atlas_id;
        lib.next_custom_atlas_id = lib.next_custom_atlas_id.saturating_add(1);
        id
    };
    register_custom_mesh_obj_at(atlas_id, obj_source, directional)
}

/// Registers or overrides the visual material parameters for `atlas_id`.
pub fn set_custom_material(atlas_id: i16, spec: CustomMaterialSpec) {
    if let Ok(mut lib) = mesh_library_lock().lock() {
        lib.custom_materials.insert(atlas_id, spec);
    }
}

/// Associates `atlas_id` with a JVM-registered custom textured/shader pass (`pass_id >= 0`).
pub fn set_custom_pass(atlas_id: i16, pass_id: i32) {
    if let Ok(mut lib) = mesh_library_lock().lock() {
        if pass_id >= 0 {
            lib.custom_pass_by_atlas.insert(atlas_id, pass_id);
        } else {
            lib.custom_pass_by_atlas.remove(&atlas_id);
        }
    }
}

/// Clears all custom textured/shader pass bindings before a resource-pack reload.
pub fn clear_custom_passes() {
    if let Ok(mut lib) = mesh_library_lock().lock() {
        lib.custom_pass_by_atlas.clear();
    }
}

/// Converts an integer style mode (`0=standard, 1=orb_glow, 2=amulet, 3=laser, 4=rainbow_laser`)
/// into the shader's `style` float encoding.
pub const fn style_mode_to_float(mode: i32) -> f32 {
    match mode {
        1 => STYLE_ORB_GLOW,
        2 => STYLE_AMULET,
        3 => STYLE_LASER,
        4 => STYLE_RAINBOW_LASER,
        _ => STYLE_STANDARD,
    }
}

/// Draw slice of contiguous instances for one [`MeshKind`] inside the packed instance buffer.
#[derive(Clone, Copy, Debug, Default)]
pub struct MeshDrawBucket {
    pub first_index: u32,
    pub index_count: u32,
    pub first_instance: u32,
    pub instance_count: u32,
}

/// Draw slice of contiguous instances for a custom textured/shader pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct CustomMeshDrawBucket {
    pub first_index: u32,
    pub index_count: u32,
    pub first_instance: u32,
    pub instance_count: u32,
    pub pass_id: i32,
}

/// Packed CPU frame ready for a single contiguous `memcpy` into RenderPearl `TransientMemory`.
#[derive(Default)]
pub struct PackedInstancedFrame {
    /// Contiguous `48 B/instance` bytes ordered by standard mesh buckets, then custom pass buckets.
    pub instance_bytes: Vec<u8>,
    /// Non-empty `drawIndexed` buckets for the built-in 3-pass Core/Shell/Bloom pipeline.
    pub buckets: Vec<MeshDrawBucket>,
    /// Non-empty `drawIndexed` buckets for custom textured (`Sampler0`) or custom GLSL shader passes.
    pub custom_buckets: Vec<CustomMeshDrawBucket>,
    /// Total 3D instances in `instance_bytes`.
    pub total_instances: usize,
    /// Distant LOD billboard bytes (`DefaultVertexFormat.PARTICLE`, `28 B/vertex`).
    pub billboard_bytes: Vec<u8>,
    /// Distant LOD billboard vertex count (`billboard_bytes.len() / 28`).
    pub billboard_vertices: usize,
}

/// Reusable scratch buckets so per-frame packing performs zero heap allocations in steady state.
#[derive(Default)]
pub struct FramePackerScratch {
    per_slot: Vec<Vec<[u8; INSTANCE_BYTES]>>,
    per_custom: HashMap<(usize, i32), Vec<[u8; INSTANCE_BYTES]>>,
    /// Single unified `ExportInstanceAbi` buffer for BOTH Tier-B GPU & Tier-A dynamic casts!
    evaluated_instances: Vec<ExportInstanceAbi>,
    pub frame: PackedInstancedFrame,
}

impl FramePackerScratch {
    /// Evaluates all visible casts (both Tier-B static and Tier-A dynamic) through the single
    /// unified [`ExportInstanceAbi`] contract from `kiseki-render`, then buckets them into
    /// `48 B/instance` Vulkan hardware-instanced mesh draws + distant billboard LOD.
    pub fn pack_visible_frame(
        &mut self,
        client: &mut ClientScheduler,
        camera: &CameraSnapshot,
        sim_time: f64,
    ) {
        let Ok(lib) = mesh_library_lock().lock() else {
            return;
        };
        if self.per_slot.len() < lib.ranges.len() {
            self.per_slot.resize_with(lib.ranges.len(), Vec::new);
        }
        for bucket in &mut self.per_slot {
            bucket.clear();
        }
        for bucket in self.per_custom.values_mut() {
            bucket.clear();
        }
        self.evaluated_instances.clear();
        self.frame.instance_bytes.clear();
        self.frame.buckets.clear();
        self.frame.custom_buckets.clear();
        self.frame.total_instances = 0;
        self.frame.billboard_bytes.clear();
        self.frame.billboard_vertices = 0;

        // Advance deterministic client-side triggers (`on time`, `homing`, `enter`/`exit`)
        // using authoritative server-synced `EntitySnapshotsBatch` (zero per-bullet traffic).
        // `WallReflect` never fires here (`empty_env`) and is applied via server `UnitTransitionsBatch`.
        client.advance_fallback_triggers(&[]);

        // ONE unified extraction path for ALL casts (Tier-B + Tier-A -> ExportInstanceAbi)!
        client.extract_all_visible_instances(
            camera,
            sim_time,
            MAX_RENDER_DISTANCE,
            &mut self.evaluated_instances,
        );
        if self.evaluated_instances.is_empty() {
            return;
        }

        let cam_right = [
            camera.right.x as f32,
            camera.right.y as f32,
            camera.right.z as f32,
        ];
        let cam_up = [camera.up.x as f32, camera.up.y as f32, camera.up.z as f32];
        let lod_dist_sq = MESH_LOD_DISTANCE * MESH_LOD_DISTANCE;
        // Angular-size LOD: downgrade tiny distant 3D bullets (`radius / dist < 0.0045`, ~6-8 px)
        // to 2-triangle billboards while keeping large orbs/stars 3D across the full view range.
        const MESH_MIN_ANGULAR_RADIUS_SQ: f32 = 0.0045 * 0.0045;
        let max_dist_sq = MAX_RENDER_DISTANCE * MAX_RENDER_DISTANCE;
        let sim_t_f32 = sim_time as f32;
        let has_custom_atlas = !lib.custom_atlas_map.is_empty();
        let has_custom_mat = !lib.custom_materials.is_empty();
        let has_custom_pass = !lib.custom_pass_by_atlas.is_empty();

        let mut total_inst = 0usize;
        let mut total_bb = 0usize;

        for inst in &self.evaluated_instances {
            let rel = [inst.pos_radius[0], inst.pos_radius[1], inst.pos_radius[2]];
            let dist_sq = rel[0] * rel[0] + rel[1] * rel[1] + rel[2] * rel[2];
            if dist_sq > max_dist_sq {
                continue;
            }
            let dissolve = inst.material_meta[1].clamp(0.0, 1.0);
            let alpha_f = (inst.color_rgba[3] * (1.0 - dissolve)).clamp(0.0, 1.0);
            let a_u8 = (alpha_f * 255.0) as u8;
            if a_u8 == 0 {
                continue;
            }
            let rgba = [
                (inst.color_rgba[0].clamp(0.0, 1.0) * 255.0) as u8,
                (inst.color_rgba[1].clamp(0.0, 1.0) * 255.0) as u8,
                (inst.color_rgba[2].clamp(0.0, 1.0) * 255.0) as u8,
                a_u8,
            ];
            let atlas_id = (inst.material_meta[2].max(0.0) + 0.5) as i16;
            let half_axis = [
                inst.shape_extent[0],
                inst.shape_extent[1],
                inst.shape_extent[2],
            ];
            let tube_r = inst.shape_extent[3];
            let half_len = (half_axis[0] * half_axis[0]
                + half_axis[1] * half_axis[1]
                + half_axis[2] * half_axis[2])
            .sqrt();
            let is_capsule = tube_r > 0.0 && half_len > 1e-4;
            let is_energy_ring = atlas_id == 4;
            let approx_r = inst.pos_radius[3].max(0.14) * 1.15;
            let custom_pass_id = if has_custom_pass {
                lib.custom_pass_by_atlas.get(&atlas_id).copied()
            } else {
                None
            };
            let keep_3d = custom_pass_id.is_some()
                || (dist_sq < lod_dist_sq
                    && (approx_r * approx_r) >= dist_sq * MESH_MIN_ANGULAR_RADIUS_SQ);

            let mesh_slot: Option<(usize, bool)> = if is_energy_ring {
                Some((MeshKind::Torus as usize, false))
            } else if is_capsule {
                Some((MeshKind::Capsule as usize, true))
            } else if keep_3d {
                if has_custom_atlas
                    && let Some(&(custom_slot, directional)) = lib.custom_atlas_map.get(&atlas_id)
                {
                    Some((custom_slot, directional))
                } else if let Some(kind) = MeshKind::from_atlas(atlas_id) {
                    Some((kind as usize, kind != MeshKind::Sphere))
                } else {
                    // Safe fallback to Sphere (`orb`) when a client lacks the custom resource pack.
                    Some((MeshKind::Sphere as usize, false))
                }
            } else {
                None
            };

            if let Some((slot_idx, is_directional)) = mesh_slot
                && total_inst < MAX_INSTANCES
            {
                let custom_mat = if has_custom_mat {
                    lib.custom_materials.get(&atlas_id).copied()
                } else {
                    None
                };
                let rec = if is_energy_ring {
                    let ring_r = if is_capsule {
                        tube_r.max(0.20)
                    } else {
                        inst.pos_radius[3].max(0.14) * 1.15
                    };
                    let (core_scale, shell_scale, style) = custom_mat
                        .map(|m| (m.core_scale, m.shell_scale, m.style))
                        .unwrap_or_else(|| mesh_scales_and_style(atlas_id));
                    encode_instance(
                        [rel[0], rel[1], rel[2], ring_r],
                        [half_axis[0], half_axis[1], half_axis[2], 0.0],
                        rgba,
                        [core_scale, shell_scale, style],
                    )
                } else if is_capsule {
                    let reach = if inst.params[2] > 0.0 {
                        inst.params[2].clamp(0.01, 1.0)
                    } else {
                        1.0
                    };
                    let tele_mix = if inst.params[3] < 0.0 {
                        (-inst.params[3]).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let width_scale = if inst.params[3] > 0.0 {
                        inst.params[3].clamp(0.0, 1.0)
                    } else if inst.params[3] < 0.0 {
                        0.0
                    } else {
                        1.0
                    };
                    let shift = -(1.0 - reach);
                    let adj_rel = [
                        rel[0] + half_axis[0] * shift,
                        rel[1] + half_axis[1] * shift,
                        rel[2] + half_axis[2] * shift,
                    ];
                    let eff_half_len = (half_len * reach).max(0.05);
                    let (eff_r, core_s, shell_s, style) = if tele_mix > 0.5 {
                        ((tube_r * 0.14).max(0.036), 0.55, 1.55, STYLE_TELEGRAPH_LASER)
                    } else {
                        let active_r = tube_r.max(0.05) * width_scale.max(0.09) * 1.28;
                        let (cs, ss, st) = custom_mat
                            .map(|m| (m.core_scale, m.shell_scale, m.style))
                            .unwrap_or_else(|| {
                                let style = if atlas_id == 6 {
                                    STYLE_RAINBOW_LASER
                                } else {
                                    STYLE_LASER
                                };
                                (0.52, 1.60, style)
                            });
                        (active_r, cs, ss, st)
                    };
                    encode_instance(
                        [adj_rel[0], adj_rel[1], adj_rel[2], eff_r],
                        [half_axis[0], half_axis[1], half_axis[2], eff_half_len],
                        rgba,
                        [core_s, shell_s, style],
                    )
                } else {
                    let (core_scale, shell_scale, style) = custom_mat
                        .map(|m| (m.core_scale, m.shell_scale, m.style))
                        .unwrap_or_else(|| mesh_scales_and_style(atlas_id));
                    let condense = if inst.params[3] > 0.0 && inst.params[3] < 0.999 {
                        1.45 - 0.45 * inst.params[3]
                    } else {
                        1.0
                    };
                    let base_radius = inst.pos_radius[3].max(0.14) * 1.15 * condense;
                    let shot_spin = inst.params[2];
                    let spin = if shot_spin.abs() > 1e-4 {
                        sim_t_f32 * shot_spin
                    } else {
                        custom_mat
                            .map(|m| sim_t_f32 * m.spin_rate)
                            .unwrap_or_else(|| {
                                if slot_idx == MeshKind::Star5 as usize
                                    || slot_idx == MeshKind::Diamond as usize
                                {
                                    sim_t_f32 * spin_rate(atlas_id)
                                } else {
                                    0.0
                                }
                            })
                    };
                    let dir = if is_directional {
                        half_axis
                    } else {
                        [0.0, 0.0, 1.0]
                    };
                    encode_instance(
                        [rel[0], rel[1], rel[2], base_radius],
                        [dir[0], dir[1], dir[2], spin],
                        rgba,
                        [core_scale, shell_scale, style],
                    )
                };

                if let Some(pass_id) = custom_pass_id {
                    self.per_custom
                        .entry((slot_idx, pass_id))
                        .or_default()
                        .push(rec);
                } else {
                    self.per_slot[slot_idx].push(rec);
                }
                total_inst += 1;
                continue;
            }

            if total_bb < MAX_TRANSIENT_BILLBOARDS {
                let old_len = self.frame.billboard_bytes.len();
                self.frame
                    .billboard_bytes
                    .resize(old_len + BYTES_PER_BILLBOARD, 0);
                write_instance_billboard(
                    inst,
                    cam_right,
                    cam_up,
                    rgba,
                    atlas_id,
                    &mut self.frame.billboard_bytes[old_len..old_len + BYTES_PER_BILLBOARD],
                );
                total_bb += 1;
            }
        }

        self.frame
            .instance_bytes
            .reserve(total_inst * INSTANCE_BYTES);
        let mut cursor = 0u32;
        for (slot_idx, records) in self.per_slot.iter().enumerate() {
            if records.is_empty() {
                continue;
            }
            let count = records.len() as u32;
            let range = lib.ranges[slot_idx];
            self.frame.buckets.push(MeshDrawBucket {
                first_index: range.first_index,
                index_count: range.index_count,
                first_instance: cursor,
                instance_count: count,
            });
            for rec in records {
                self.frame.instance_bytes.extend_from_slice(rec);
            }
            cursor += count;
        }
        for (&(slot_idx, pass_id), records) in &self.per_custom {
            if records.is_empty() {
                continue;
            }
            let count = records.len() as u32;
            let range = lib.ranges[slot_idx];
            self.frame.custom_buckets.push(CustomMeshDrawBucket {
                first_index: range.first_index,
                index_count: range.index_count,
                first_instance: cursor,
                instance_count: count,
                pass_id,
            });
            for rec in records {
                self.frame.instance_bytes.extend_from_slice(rec);
            }
            cursor += count;
        }

        self.frame.total_instances = total_inst;
        self.frame.billboard_vertices = total_bb * VERTICES_PER_BILLBOARD;
    }
}

#[inline]
fn encode_instance(
    pos_scale: [f32; 4],
    dir_spin: [f32; 4],
    rgba: [u8; 4],
    meta: [f32; 3],
) -> [u8; INSTANCE_BYTES] {
    let mut out = [0u8; INSTANCE_BYTES];
    out[0..4].copy_from_slice(&pos_scale[0].to_le_bytes());
    out[4..8].copy_from_slice(&pos_scale[1].to_le_bytes());
    out[8..12].copy_from_slice(&pos_scale[2].to_le_bytes());
    out[12..16].copy_from_slice(&pos_scale[3].to_le_bytes());
    out[16..20].copy_from_slice(&dir_spin[0].to_le_bytes());
    out[20..24].copy_from_slice(&dir_spin[1].to_le_bytes());
    out[24..28].copy_from_slice(&dir_spin[2].to_le_bytes());
    out[28..32].copy_from_slice(&dir_spin[3].to_le_bytes());
    out[32..36].copy_from_slice(&rgba);
    out[36..40].copy_from_slice(&meta[0].to_le_bytes());
    out[40..44].copy_from_slice(&meta[1].to_le_bytes());
    out[44..48].copy_from_slice(&meta[2].to_le_bytes());
    out
}

#[inline]
fn mesh_scales_and_style(atlas_id: i16) -> (f32, f32, f32) {
    match atlas_id {
        0 => (0.68, 1.08, STYLE_STANDARD),
        1 => (0.58, 1.30, STYLE_ORB_GLOW),
        4 => (0.95, 1.15, STYLE_STANDARD),
        10 => (0.86, 1.06, STYLE_AMULET),
        11 => (0.88, 1.08, STYLE_BUTTERFLY),
        14 => (0.86, 1.02, STYLE_KNIFE),
        _ => (0.70, 1.12, STYLE_STANDARD),
    }
}

#[inline]
fn spin_rate(atlas_id: i16) -> f32 {
    match atlas_id {
        2 => 2.6,
        3 => 1.5,
        5 => 2.2,
        _ => 0.0,
    }
}

// ---------------------------------------------------------------------------
// High-Precision Static Indexed Mesh Builders (uploaded ONCE to VRAM!)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct StaticVert {
    pos: [f32; 3],
    normal: [f32; 3],
}

fn build_initial_mesh_library() -> DynamicMeshLibrary {
    let mut verts: Vec<StaticVert> = Vec::with_capacity(6144);
    let mut indices: Vec<u32> = Vec::with_capacity(16384);
    let mut ranges = vec![MeshIndexRange::default(); MeshKind::COUNT];

    ranges[MeshKind::Sphere as usize] = record_mesh(&mut indices, |idx| {
        push_uv_sphere(&mut verts, idx, 12, 8);
    });
    ranges[MeshKind::Star5 as usize] = record_mesh(&mut indices, |idx| {
        push_star5_3d(&mut verts, idx);
    });
    ranges[MeshKind::Diamond as usize] = record_mesh(&mut indices, |idx| {
        push_cut_crystal(&mut verts, idx, 8, 0.62, 1.42, 1.42, 0.28);
    });
    ranges[MeshKind::Rice as usize] = record_mesh(&mut indices, |idx| {
        push_smooth_spindle(&mut verts, idx, 10, 8, 0.48, 1.52, 1.08);
    });
    ranges[MeshKind::Amulet as usize] = record_mesh(&mut indices, |idx| {
        push_beveled_amulet(&mut verts, idx, 0.58, 0.11, 0.98);
    });
    ranges[MeshKind::Butterfly as usize] = record_mesh(&mut indices, |idx| {
        push_butterfly_3d(&mut verts, idx);
    });
    ranges[MeshKind::Heart as usize] = record_mesh(&mut indices, |idx| {
        push_heart_3d(&mut verts, idx);
    });
    ranges[MeshKind::Crescent as usize] = record_mesh(&mut indices, |idx| {
        push_crescent_3d(&mut verts, idx);
    });
    ranges[MeshKind::Torus as usize] = record_mesh(&mut indices, |idx| {
        push_torus_3d(&mut verts, idx, 20, 8, 1.0, 0.085);
    });
    ranges[MeshKind::Capsule as usize] = record_mesh(&mut indices, |idx| {
        push_capsule_3d(&mut verts, idx, 14, 4, 4);
    });
    ranges[MeshKind::Knife as usize] = record_mesh(&mut indices, |idx| {
        push_knife_3d(&mut verts, idx);
    });
    ranges[MeshKind::Arrow as usize] = record_mesh(&mut indices, |idx| {
        push_arrow_3d(&mut verts, idx);
    });
    ranges[MeshKind::Scale as usize] = record_mesh(&mut indices, |idx| {
        push_scale_3d(&mut verts, idx);
    });
    ranges[MeshKind::Kunai as usize] = record_mesh(&mut indices, |idx| {
        push_kunai_3d(&mut verts, idx);
    });
    ranges[MeshKind::Oval as usize] = record_mesh(&mut indices, |idx| {
        push_oval_3d(&mut verts, idx, 12, 8);
    });
    ranges[MeshKind::Quad as usize] = record_mesh(&mut indices, |idx| {
        let base = verts.len() as u32;
        verts.push(StaticVert { pos: [-1.0, -1.0, 0.0], normal: [0.0, 0.0, 1.0] });
        verts.push(StaticVert { pos: [1.0, -1.0, 0.0], normal: [0.0, 0.0, 1.0] });
        verts.push(StaticVert { pos: [1.0, 1.0, 0.0], normal: [0.0, 0.0, 1.0] });
        verts.push(StaticVert { pos: [-1.0, 1.0, 0.0], normal: [0.0, 0.0, 1.0] });
        idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    });

    let mut vertex_bytes = Vec::with_capacity(verts.len() * STATIC_VERTEX_BYTES);
    for v in &verts {
        for c in v.pos {
            vertex_bytes.extend_from_slice(&c.to_le_bytes());
        }
        for c in v.normal {
            vertex_bytes.extend_from_slice(&c.to_le_bytes());
        }
        let uv = spherical_uv(v.pos);
        vertex_bytes.extend_from_slice(&uv[0].to_le_bytes());
        vertex_bytes.extend_from_slice(&uv[1].to_le_bytes());
    }
    let mut index_bytes = Vec::with_capacity(indices.len() * 4);
    for &i in &indices {
        index_bytes.extend_from_slice(&i.to_le_bytes());
    }

    DynamicMeshLibrary {
        epoch: 1,
        vertex_bytes,
        index_bytes,
        vertex_count: verts.len() as u32,
        ranges,
        custom_atlas_map: HashMap::new(),
        next_custom_atlas_id: 32,
        custom_materials: HashMap::new(),
        custom_pass_by_atlas: HashMap::new(),
    }
}

#[inline]
fn spherical_uv(pos: [f32; 3]) -> [f32; 2] {
    let len = (pos[0] * pos[0] + pos[1] * pos[1] + pos[2] * pos[2]).sqrt();
    if len <= 1e-6 {
        return [0.5, 0.5];
    }
    let u = pos[0].atan2(pos[2]) / std::f32::consts::TAU + 0.5;
    let v = 0.5 - (pos[1] / len).clamp(-1.0, 1.0).asin() / std::f32::consts::PI;
    [u, v]
}

/// Minimal zero-dependency Wavefront `.obj` parser supporting `v`, `vt`, `vn`, and convex `f` faces.
fn parse_obj_mesh(obj_source: &str) -> Result<(Vec<(StaticVert, [f32; 2])>, Vec<u32>), String> {
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut verts: Vec<(StaticVert, [f32; 2])> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();

    for line in obj_source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(head) = parts.next() else {
            continue;
        };
        match head {
            "v" => {
                let x: f32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
                let y: f32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
                let z: f32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
                positions.push([x, y, z]);
            }
            "vt" => {
                let u: f32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
                let v: f32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
                // Flip V to match top-left PNG image origin in Minecraft resource packs.
                uvs.push([u, 1.0 - v]);
            }
            "vn" => {
                let x: f32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
                let y: f32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1.0);
                let z: f32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
                normals.push(normalize3([x, y, z]));
            }
            "f" => {
                let mut face: Vec<([f32; 3], Option<[f32; 2]>, Option<[f32; 3]>)> = Vec::new();
                for tok in parts {
                    let mut segs = tok.split('/');
                    let Some(vi_str) = segs.next() else {
                        continue;
                    };
                    let Ok(vi_raw) = vi_str.parse::<isize>() else {
                        continue;
                    };
                    let vi = if vi_raw < 0 {
                        (positions.len() as isize + vi_raw) as usize
                    } else {
                        (vi_raw - 1) as usize
                    };
                    let Some(&p) = positions.get(vi) else {
                        continue;
                    };
                    let vt = segs.next().and_then(|s| s.parse::<isize>().ok()).and_then(|t| {
                        let ti = if t < 0 {
                            (uvs.len() as isize + t) as usize
                        } else {
                            (t - 1) as usize
                        };
                        uvs.get(ti).copied()
                    });
                    let vn = segs.next().and_then(|s| s.parse::<isize>().ok()).and_then(|n| {
                        let ni = if n < 0 {
                            (normals.len() as isize + n) as usize
                        } else {
                            (n - 1) as usize
                        };
                        normals.get(ni).copied()
                    });
                    face.push((p, vt, vn));
                }
                if face.len() < 3 {
                    continue;
                }
                for k in 1..(face.len() - 1) {
                    let (p0, t0, n0) = face[0];
                    let (p1, t1, n1) = face[k];
                    let (p2, t2, n2) = face[k + 1];
                    let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
                    let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
                    let flat = normalize3([
                        e1[1] * e2[2] - e1[2] * e2[1],
                        e1[2] * e2[0] - e1[0] * e2[2],
                        e1[0] * e2[1] - e1[1] * e2[0],
                    ]);
                    let base = verts.len() as u32;
                    verts.push((StaticVert { pos: p0, normal: n0.unwrap_or(flat) }, t0.unwrap_or_else(|| spherical_uv(p0))));
                    verts.push((StaticVert { pos: p1, normal: n1.unwrap_or(flat) }, t1.unwrap_or_else(|| spherical_uv(p1))));
                    verts.push((StaticVert { pos: p2, normal: n2.unwrap_or(flat) }, t2.unwrap_or_else(|| spherical_uv(p2))));
                    indices.push(base);
                    indices.push(base + 1);
                    indices.push(base + 2);
                }
            }
            _ => {}
        }
    }

    if verts.is_empty() || indices.is_empty() {
        return Err("OBJ mesh contains no valid faces".to_string());
    }
    Ok((verts, indices))
}

fn record_mesh<F: FnOnce(&mut Vec<u32>)>(indices: &mut Vec<u32>, build: F) -> MeshIndexRange {
    let first_index = indices.len() as u32;
    build(indices);
    let index_count = (indices.len() as u32) - first_index;
    MeshIndexRange {
        first_index,
        index_count,
    }
}

#[inline]
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-6 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn push_flat_tri(
    verts: &mut Vec<StaticVert>,
    indices: &mut Vec<u32>,
    a: [f32; 3],
    b: [f32; 3],
    c: [f32; 3],
) {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let n = normalize3(cross3(ab, ac));
    let base = verts.len() as u32;
    verts.push(StaticVert { pos: a, normal: n });
    verts.push(StaticVert { pos: b, normal: n });
    verts.push(StaticVert { pos: c, normal: n });
    indices.extend_from_slice(&[base, base + 1, base + 2]);
}

fn push_flat_quad(
    verts: &mut Vec<StaticVert>,
    indices: &mut Vec<u32>,
    a: [f32; 3],
    b: [f32; 3],
    c: [f32; 3],
    d: [f32; 3],
) {
    push_flat_tri(verts, indices, a, b, c);
    push_flat_tri(verts, indices, a, c, d);
}

fn push_uv_sphere(verts: &mut Vec<StaticVert>, indices: &mut Vec<u32>, slices: u32, stacks: u32) {
    let base = verts.len() as u32;
    for st in 0..=stacks {
        let v = st as f32 / stacks as f32;
        let phi = std::f32::consts::PI * v;
        let (sp, cp) = phi.sin_cos();
        for sl in 0..=slices {
            let u = sl as f32 / slices as f32;
            let theta = std::f32::consts::TAU * u;
            let (st_a, ct_a) = theta.sin_cos();
            let p = [sp * ct_a, cp, sp * st_a];
            verts.push(StaticVert { pos: p, normal: p });
        }
    }
    let stride = slices + 1;
    for st in 0..stacks {
        for sl in 0..slices {
            let i0 = base + st * stride + sl;
            let i1 = i0 + 1;
            let i2 = i0 + stride;
            let i3 = i2 + 1;
            indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
        }
    }
}

fn push_smooth_spindle(
    verts: &mut Vec<StaticVert>,
    indices: &mut Vec<u32>,
    radial_segs: u32,
    length_segs: u32,
    max_radius: f32,
    front_len: f32,
    back_len: f32,
) {
    let base = verts.len() as u32;
    let stride = radial_segs + 1;
    for l in 0..=length_segs {
        let u = l as f32 / length_segs as f32;
        let phi = std::f32::consts::PI * u;
        let z = if u < 0.5 {
            -back_len * phi.cos()
        } else {
            -front_len * phi.cos()
        };
        let r = max_radius * phi.sin() * (0.88 + 0.24 * u);
        let nz = -phi.cos();
        let nr = phi.sin();
        for s in 0..=radial_segs {
            let theta = std::f32::consts::TAU * (s as f32 / radial_segs as f32);
            let (st, ct) = theta.sin_cos();
            verts.push(StaticVert {
                pos: [r * ct, r * st, z],
                normal: normalize3([nr * ct, nr * st, nz]),
            });
        }
    }
    for l in 0..length_segs {
        for s in 0..radial_segs {
            let i0 = base + l * stride + s;
            let i1 = i0 + 1;
            let i2 = i0 + stride;
            let i3 = i2 + 1;
            indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
        }
    }
}

/// Cut-gem 3D crystal with an octagonal girdle band and tapered nose/tail tips (`diamond` / `sparkle_4`).
fn push_cut_crystal(
    verts: &mut Vec<StaticVert>,
    indices: &mut Vec<u32>,
    sides: u32,
    radius: f32,
    front_len: f32,
    back_len: f32,
    girdle_half: f32,
) {
    let tip_f = [0.0, 0.0, front_len];
    let tip_b = [0.0, 0.0, -back_len];
    let crown_r = radius * 0.86;
    for i in 0..sides {
        let a0 = std::f32::consts::TAU * (i as f32) / (sides as f32);
        let a1 = std::f32::consts::TAU * ((i + 1) as f32) / (sides as f32);
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let f0 = [crown_r * c0, crown_r * s0, girdle_half];
        let f1 = [crown_r * c1, crown_r * s1, girdle_half];
        let m0 = [radius * c0, radius * s0, 0.0];
        let m1 = [radius * c1, radius * s1, 0.0];
        let b0 = [crown_r * c0, crown_r * s0, -girdle_half];
        let b1 = [crown_r * c1, crown_r * s1, -girdle_half];
        push_flat_tri(verts, indices, tip_f, f0, f1);
        push_flat_quad(verts, indices, f0, m0, m1, f1);
        push_flat_quad(verts, indices, m0, b0, b1, m1);
        push_flat_tri(verts, indices, tip_b, b1, b0);
    }
}

/// Plump beveled 3D 5-point Touhou crystal star (`star_5`) with inner shoulder ring + twin domes.
fn push_star5_3d(verts: &mut Vec<StaticVert>, indices: &mut Vec<u32>) {
    let apex_f = [0.0, 0.0, 0.52];
    let apex_b = [0.0, 0.0, -0.52];
    let outer_r = 1.14_f32;
    let inner_r = 0.50_f32;
    let shoulder_scale = 0.58_f32;
    let shoulder_z = 0.30_f32;
    let pts = 10;
    for i in 0..pts {
        let a0 = std::f32::consts::TAU * (i as f32) / (pts as f32);
        let a1 = std::f32::consts::TAU * ((i + 1) as f32) / (pts as f32);
        let r0 = if i % 2 == 0 { outer_r } else { inner_r };
        let r1 = if (i + 1) % 2 == 0 { outer_r } else { inner_r };
        let e0 = [r0 * a0.cos(), r0 * a0.sin(), 0.0];
        let e1 = [r1 * a1.cos(), r1 * a1.sin(), 0.0];
        let sf0 = [e0[0] * shoulder_scale, e0[1] * shoulder_scale, shoulder_z];
        let sf1 = [e1[0] * shoulder_scale, e1[1] * shoulder_scale, shoulder_z];
        let sb0 = [e0[0] * shoulder_scale, e0[1] * shoulder_scale, -shoulder_z];
        let sb1 = [e1[0] * shoulder_scale, e1[1] * shoulder_scale, -shoulder_z];
        // Front beveled crown + outer ray facets
        push_flat_tri(verts, indices, apex_f, sf0, sf1);
        push_flat_quad(verts, indices, sf0, e0, e1, sf1);
        // Back beveled crown + outer ray facets
        push_flat_tri(verts, indices, apex_b, sb1, sb0);
        push_flat_quad(verts, indices, sb1, e1, e0, sb0);
    }
}

/// Beveled 3D Ofuda / Amulet talisman card (`amulet`) with chamfered edges for crisp rim lighting.
fn push_beveled_amulet(
    verts: &mut Vec<StaticVert>,
    indices: &mut Vec<u32>,
    hx: f32,
    hy: f32,
    hz: f32,
) {
    let bx = hx * 0.84;
    let bz = hz * 0.88;
    // Inner raised faces (+Y / -Y)
    let t = [[-bx, hy, -bz], [bx, hy, -bz], [bx, hy, bz], [-bx, hy, bz]];
    let b = [[-bx, -hy, -bz], [bx, -hy, -bz], [bx, -hy, bz], [-bx, -hy, bz]];
    // Outer chamfered rim (y = 0)
    let m = [[-hx, 0.0, -hz], [hx, 0.0, -hz], [hx, 0.0, hz], [-hx, 0.0, hz]];

    // Top & bottom flat paper faces
    push_flat_quad(verts, indices, t[0], t[1], t[2], t[3]);
    push_flat_quad(verts, indices, b[3], b[2], b[1], b[0]);

    // 4 beveled edges around top and bottom
    for i in 0..4 {
        let j = (i + 1) % 4;
        push_flat_quad(verts, indices, m[i], m[j], t[j], t[i]);
        push_flat_quad(verts, indices, b[i], b[j], m[j], m[i]);
    }
}

/// Sculpted 3D Touhou swallowtail butterfly (`butterfly`) with arched, thick beveled wings
/// and a smooth spindle body pointing along `+Z`.
fn push_butterfly_3d(verts: &mut Vec<StaticVert>, indices: &mut Vec<u32>) {
    // Smooth sleek thorax + abdomen
    push_smooth_spindle(verts, indices, 10, 6, 0.17, 0.92, 0.82);

    // Symmetric curved, beveled 3D upper & lower wings
    for &sign in &[-1.0_f32, 1.0_f32] {
        // Upper forewing contour (curved swept Touhou wing)
        let u_root_f = [sign * 0.10, 0.02, 0.50];
        let u_lead = [sign * 0.68, 0.24, 0.86];
        let u_tip = [sign * 1.24, 0.38, 0.52];
        let u_outer = [sign * 1.06, 0.28, 0.02];
        let u_root_m = [sign * 0.10, 0.0, -0.02];
        let u_mid_top = [sign * 0.66, 0.28, 0.36];
        let u_mid_bot = [sign * 0.66, 0.14, 0.36];
        let u_ring = [u_root_f, u_lead, u_tip, u_outer, u_root_m];
        for i in 0..u_ring.len() {
            let p0 = u_ring[i];
            let p1 = u_ring[(i + 1) % u_ring.len()];
            push_flat_tri(verts, indices, u_mid_top, p0, p1);
            push_flat_tri(verts, indices, u_mid_bot, p1, p0);
        }

        // Lower hindwing contour (rounded scalloped lower lobe)
        let l_root_m = [sign * 0.10, 0.0, -0.02];
        let l_outer = [sign * 0.84, 0.20, -0.18];
        let l_tip = [sign * 0.72, 0.18, -0.78];
        let l_tail = [sign * 0.36, 0.10, -0.94];
        let l_root_b = [sign * 0.08, 0.0, -0.58];
        let l_mid_top = [sign * 0.44, 0.17, -0.46];
        let l_mid_bot = [sign * 0.44, 0.06, -0.46];
        let l_ring = [l_root_m, l_outer, l_tip, l_tail, l_root_b];
        for i in 0..l_ring.len() {
            let p0 = l_ring[i];
            let p1 = l_ring[(i + 1) % l_ring.len()];
            push_flat_tri(verts, indices, l_mid_top, p0, p1);
            push_flat_tri(verts, indices, l_mid_bot, p1, p0);
        }
    }
}

/// Smoothly puffed 3D pillow heart (`heart`) with multi-ring domed profile pointing along `+Z`.
fn push_heart_3d(verts: &mut Vec<StaticVert>, indices: &mut Vec<u32>) {
    let steps = 24usize;
    let rings = 4usize; // 0 = equator -> rings = dome apex
    let max_y = 0.44_f32;
    let center = [0.0_f32, 0.0_f32, 0.08_f32];

    let mut contour = Vec::with_capacity(steps);
    for i in 0..steps {
        let t = std::f32::consts::TAU * (i as f32) / (steps as f32);
        let hx = 16.0 * t.sin().powi(3);
        let hz =
            -(13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos());
        contour.push([hx / 15.2, hz / 15.2]);
    }

    // Build smooth domed top and bottom halves
    for &sign in &[1.0_f32, -1.0_f32] {
        let base = verts.len() as u32;
        for r in 0..=rings {
            let frac = r as f32 / rings as f32;
            let phi = frac * std::f32::consts::FRAC_PI_2;
            let radial = phi.cos();
            let y = sign * max_y * phi.sin();
            for i in 0..steps {
                let [cx, cz] = contour[i];
                let px = center[0] + (cx - center[0]) * radial;
                let pz = center[2] + (cz - center[2]) * radial;
                let nx = (cx - center[0]) * radial;
                let nz = (cz - center[2]) * radial;
                let ny = sign * (phi.sin().max(0.18));
                verts.push(StaticVert {
                    pos: [px, y, pz],
                    normal: normalize3([nx, ny, nz]),
                });
            }
        }
        for r in 0..rings {
            for i in 0..steps {
                let next_i = (i + 1) % steps;
                let i0 = base + (r * steps + i) as u32;
                let i1 = base + (r * steps + next_i) as u32;
                let i2 = base + ((r + 1) * steps + i) as u32;
                let i3 = base + ((r + 1) * steps + next_i) as u32;
                if sign > 0.0 {
                    indices.extend_from_slice(&[i0, i1, i2, i1, i3, i2]);
                } else {
                    indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
                }
            }
        }
    }
}

/// Smooth-beveled 24-segment curved 3D crescent moon-blade (`crescent`) facing `+Z`.
fn push_crescent_3d(verts: &mut Vec<StaticVert>, indices: &mut Vec<u32>) {
    let segs = 24;
    let half_h = 0.16_f32;
    for i in 0..segs {
        let t0 = -1.24 + 2.48 * (i as f32) / (segs as f32);
        let t1 = -1.24 + 2.48 * ((i + 1) as f32) / (segs as f32);
        let u0 = (1.0 - (t0 / 1.24).powi(2)).max(0.0);
        let u1 = (1.0 - (t1 / 1.24).powi(2)).max(0.0);
        let w0 = u0.sqrt() * 0.46 + 0.02;
        let w1 = u1.sqrt() * 0.46 + 0.02;
        let h0 = half_h * (0.25 + 0.75 * u0.sqrt());
        let h1 = half_h * (0.25 + 0.75 * u1.sqrt());
        let r_out = 1.12_f32;
        let o0 = [r_out * t0.sin(), 0.0, r_out * t0.cos() - 0.36];
        let o1 = [r_out * t1.sin(), 0.0, r_out * t1.cos() - 0.36];
        let i0 = [(r_out - w0) * t0.sin(), 0.0, (r_out - w0) * t0.cos() - 0.36];
        let i1 = [(r_out - w1) * t1.sin(), 0.0, (r_out - w1) * t1.cos() - 0.36];
        let ridge0 = [0.5 * (o0[0] + i0[0]), h0, 0.5 * (o0[2] + i0[2])];
        let ridge1 = [0.5 * (o1[0] + i1[0]), h1, 0.5 * (o1[2] + i1[2])];
        let under0 = [ridge0[0], -h0, ridge0[2]];
        let under1 = [ridge1[0], -h1, ridge1[2]];
        push_flat_quad(verts, indices, o0, o1, ridge1, ridge0);
        push_flat_quad(verts, indices, ridge0, ridge1, i1, i0);
        push_flat_quad(verts, indices, o1, o0, under0, under1);
        push_flat_quad(verts, indices, under1, under0, i0, i1);
    }
}

fn push_torus_3d(
    verts: &mut Vec<StaticVert>,
    indices: &mut Vec<u32>,
    major_segs: u32,
    minor_segs: u32,
    major_r: f32,
    minor_r: f32,
) {
    let base = verts.len() as u32;
    let stride = minor_segs + 1;
    for i in 0..=major_segs {
        let u = std::f32::consts::TAU * (i as f32) / (major_segs as f32);
        let (su, cu) = u.sin_cos();
        for j in 0..=minor_segs {
            let v = std::f32::consts::TAU * (j as f32) / (minor_segs as f32);
            let (sv, cv) = v.sin_cos();
            let radial = major_r + minor_r * cv;
            verts.push(StaticVert {
                pos: [radial * cu, radial * su, minor_r * sv],
                normal: [cv * cu, cv * su, sv],
            });
        }
    }
    for i in 0..major_segs {
        for j in 0..minor_segs {
            let i0 = base + i * stride + j;
            let i1 = i0 + 1;
            let i2 = i0 + stride;
            let i3 = i2 + 1;
            indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
        }
    }
}

fn push_capsule_3d(
    verts: &mut Vec<StaticVert>,
    indices: &mut Vec<u32>,
    radial_segs: u32,
    cap_rings: u32,
    body_rings: u32,
) {
    let base = verts.len() as u32;
    let stride = radial_segs + 1;
    let mut ring_specs: Vec<(f32, f32, f32)> = Vec::new();
    for r in 0..=cap_rings {
        let phi = -std::f32::consts::FRAC_PI_2
            + std::f32::consts::FRAC_PI_2 * (r as f32 / cap_rings as f32);
        let (sp, cp) = phi.sin_cos();
        ring_specs.push((cp, -1.0 + sp, sp));
    }
    for b in 1..body_rings {
        let z = -1.0 + 2.0 * (b as f32 / body_rings as f32);
        ring_specs.push((1.0, z, 0.0));
    }
    for r in 0..=cap_rings {
        let phi = std::f32::consts::FRAC_PI_2 * (r as f32 / cap_rings as f32);
        let (sp, cp) = phi.sin_cos();
        ring_specs.push((cp, 1.0 + sp, sp));
    }
    for &(rad, z_enc, nz) in &ring_specs {
        for s in 0..=radial_segs {
            let theta = std::f32::consts::TAU * (s as f32 / radial_segs as f32);
            let (st, ct) = theta.sin_cos();
            verts.push(StaticVert {
                pos: [rad * ct, rad * st, z_enc],
                normal: normalize3([rad * ct, rad * st, nz]),
            });
        }
    }
    let total_rings = ring_specs.len() as u32;
    for r in 0..(total_rings - 1) {
        for s in 0..radial_segs {
            let i0 = base + r * stride + s;
            let i1 = i0 + 1;
            let i2 = i0 + stride;
            let i3 = i2 + 1;
            indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
        }
    }
}

fn push_box_offset(
    verts: &mut Vec<StaticVert>,
    indices: &mut Vec<u32>,
    cx: f32,
    cy: f32,
    cz: f32,
    hx: f32,
    hy: f32,
    hz: f32,
) {
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        ([0.0, 0.0, 1.0], [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]]),
        ([0.0, 0.0, -1.0], [[hx, -hy, -hz], [-hx, -hy, -hz], [-hx, hy, -hz], [hx, hy, -hz]]),
        ([1.0, 0.0, 0.0], [[hx, -hy, hz], [hx, -hy, -hz], [hx, hy, -hz], [hx, hy, hz]]),
        ([-1.0, 0.0, 0.0], [[-hx, -hy, -hz], [-hx, -hy, hz], [-hx, hy, hz], [-hx, hy, -hz]]),
        ([0.0, 1.0, 0.0], [[-hx, hy, hz], [hx, hy, hz], [hx, hy, -hz], [-hx, hy, -hz]]),
        ([0.0, -1.0, 0.0], [[-hx, -hy, -hz], [hx, -hy, -hz], [hx, -hy, hz], [-hx, -hy, hz]]),
    ];
    for (n, corners) in faces {
        let b = verts.len() as u32;
        for c in corners {
            verts.push(StaticVert {
                pos: [c[0] + cx, c[1] + cy, c[2] + cz],
                normal: n,
            });
        }
        indices.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
}

fn push_diamond_prism(
    verts: &mut Vec<StaticVert>,
    indices: &mut Vec<u32>,
    z0: f32,
    rx0: f32,
    ry0: f32,
    z1: f32,
    rx1: f32,
    ry1: f32,
) {
    let r0 = [[rx0, 0.0, z0], [0.0, ry0, z0], [-rx0, 0.0, z0], [0.0, -ry0, z0]];
    let r1 = [[rx1, 0.0, z1], [0.0, ry1, z1], [-rx1, 0.0, z1], [0.0, -ry1, z1]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        push_flat_tri(verts, indices, r0[i], r0[j], r1[j]);
        push_flat_tri(verts, indices, r0[i], r1[j], r1[i]);
    }
}

/// 3D Touhou Sakuya throwing knife (`knife`, atlas 14): hollow ring pommel handle + prominent
/// colored crossguard (`z < -0.22`) + long gleaming silver-white blade (`z >= -0.22`) facing `+Z`.
fn push_knife_3d(verts: &mut Vec<StaticVert>, indices: &mut Vec<u32>) {
    // Hollow octagonal ring handle / pommel in XZ plane (`z = -1.04..-0.44`)
    let maj_segs: u32 = 12;
    let min_segs: u32 = 6;
    let maj_r = 0.25_f32;
    let min_r = 0.085_f32;
    let ring_center_z = -0.74_f32;
    let base = verts.len() as u32;
    for i in 0..=maj_segs {
        let u = std::f32::consts::TAU * (i as f32 / maj_segs as f32);
        let (su, cu) = u.sin_cos();
        for j in 0..=min_segs {
            let v = std::f32::consts::TAU * (j as f32 / min_segs as f32);
            let (sv, cv) = v.sin_cos();
            let rad = maj_r + min_r * cv;
            let pos = [rad * cu, min_r * sv, ring_center_z + rad * su];
            let normal = [cv * cu, sv, cv * su];
            verts.push(StaticVert { pos, normal });
        }
    }
    let stride = min_segs + 1;
    for i in 0..maj_segs {
        for j in 0..min_segs {
            let a = base + i * stride + j;
            let b = a + stride;
            let c = b + 1;
            let d = a + 1;
            indices.extend_from_slice(&[a, b, d, b, c, d]);
        }
    }

    // Prominent Touhou crossguard (`z = -0.44..-0.24`, wide in X)
    push_diamond_prism(verts, indices, -0.44, 0.52, 0.11, -0.24, 0.52, 0.11);

    // Sleek silver-white blade (`z = -0.24..+1.75`): straight parallel edge -> crisp needle tip
    push_diamond_prism(verts, indices, -0.24, 0.25, 0.06, 0.92, 0.24, 0.055);
    let upper = [
        [0.24, 0.0, 0.92],
        [0.0, 0.055, 0.92],
        [-0.24, 0.0, 0.92],
        [0.0, -0.055, 0.92],
    ];
    let tip = [0.0, 0.0, 1.78];
    for i in 0..4 {
        push_flat_tri(verts, indices, upper[i], upper[(i + 1) % 4], tip);
    }
}

/// 3D Touhou arrow bullet (`arrow`, atlas 15): sharp arrowhead + slender shaft + swept fletching facing `+Z`.
fn push_arrow_3d(verts: &mut Vec<StaticVert>, indices: &mut Vec<u32>) {
    let base_ring = [[0.34, 0.0, 0.52], [0.0, 0.18, 0.52], [-0.34, 0.0, 0.52], [0.0, -0.18, 0.52]];
    let tip = [0.0, 0.0, 1.48];
    let back = [0.0, 0.0, 0.62];
    for i in 0..4 {
        let j = (i + 1) % 4;
        push_flat_tri(verts, indices, base_ring[i], base_ring[j], tip);
        push_flat_tri(verts, indices, base_ring[j], base_ring[i], back);
    }
    push_box_offset(verts, indices, 0.0, 0.0, -0.26, 0.08, 0.08, 0.88);
    push_box_offset(verts, indices, 0.0, 0.0, -0.94, 0.34, 0.035, 0.30);
    push_box_offset(verts, indices, 0.0, 0.0, -0.94, 0.035, 0.34, 0.30);
}

/// 3D Touhou directional scale / pointed-peach bullet (`scale`, atlas 16) facing `+Z`.
fn push_scale_3d(verts: &mut Vec<StaticVert>, indices: &mut Vec<u32>) {
    let segs: usize = 20;
    let mut ring: Vec<[f32; 3]> = Vec::with_capacity(segs);
    for i in 0..segs {
        let theta = std::f32::consts::TAU * (i as f32 / segs as f32);
        let (s, c) = theta.sin_cos();
        let z = if c >= 0.0 {
            1.28 * c.powf(0.82)
        } else {
            -0.84 * (-c).powf(0.90)
        };
        let taper = if c >= 0.0 { 1.0 - 0.55 * c * c } else { 1.0 - 0.12 * c * c };
        let x = 0.72 * s * taper;
        ring.push([x, 0.0, z]);
    }
    let top_apex = [0.0, 0.24, 0.05];
    let bot_apex = [0.0, -0.24, 0.05];
    for i in 0..segs {
        let j = (i + 1) % segs;
        push_flat_tri(verts, indices, ring[j], ring[i], top_apex);
        push_flat_tri(verts, indices, ring[i], ring[j], bot_apex);
    }
}

/// 3D Touhou kunai bullet (`kunai`, atlas 17): asymmetric faceted blade + tang + tail ring facing `+Z`.
fn push_kunai_3d(verts: &mut Vec<StaticVert>, indices: &mut Vec<u32>) {
    let shoulder = [[0.42, 0.0, 0.18], [0.0, 0.22, 0.18], [-0.42, 0.0, 0.18], [0.0, -0.22, 0.18]];
    let tip = [0.0, 0.0, 1.48];
    let hilt = [0.0, 0.0, -0.18];
    for i in 0..4 {
        let j = (i + 1) % 4;
        push_flat_tri(verts, indices, shoulder[i], shoulder[j], tip);
        push_flat_tri(verts, indices, shoulder[j], shoulder[i], hilt);
    }
    push_box_offset(verts, indices, 0.0, 0.0, -0.44, 0.075, 0.075, 0.28);
    let maj_segs: u32 = 12;
    let min_segs: u32 = 8;
    let maj_r = 0.24_f32;
    let min_r = 0.065_f32;
    let cz = -0.92_f32;
    let base = verts.len() as u32;
    let stride = min_segs + 1;
    for i in 0..=maj_segs {
        let u = std::f32::consts::TAU * (i as f32 / maj_segs as f32);
        let (su, cu) = u.sin_cos();
        for j in 0..=min_segs {
            let v = std::f32::consts::TAU * (j as f32 / min_segs as f32);
            let (sv, cv) = v.sin_cos();
            let r = maj_r + min_r * cv;
            let pos = [r * cu, min_r * sv, cz + r * su];
            let normal = normalize3([cv * cu, sv, cv * su]);
            verts.push(StaticVert { pos, normal });
        }
    }
    for i in 0..maj_segs {
        for j in 0..min_segs {
            let i0 = base + i * stride + j;
            let i1 = i0 + 1;
            let i2 = i0 + stride;
            let i3 = i2 + 1;
            indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
        }
    }
}

/// 3D plump oval / big-rice ellipsoid bullet (`oval`, atlas 18) elongated along `+Z`.
fn push_oval_3d(verts: &mut Vec<StaticVert>, indices: &mut Vec<u32>, segs: u32, rings: u32) {
    let (rx, ry, rz) = (0.62_f32, 0.62_f32, 1.28_f32);
    let base = verts.len() as u32;
    let stride = segs + 1;
    for r in 0..=rings {
        let v = r as f32 / rings as f32;
        let phi = std::f32::consts::PI * v;
        let (sp, cp) = phi.sin_cos();
        for s in 0..=segs {
            let u = s as f32 / segs as f32;
            let theta = std::f32::consts::TAU * u;
            let (st, ct) = theta.sin_cos();
            let nx = sp * ct;
            let ny = sp * st;
            let nz = cp;
            let pos = [rx * nx, ry * ny, rz * nz];
            let normal = normalize3([nx / rx, ny / ry, nz / rz]);
            verts.push(StaticVert { pos, normal });
        }
    }
    for r in 0..rings {
        for s in 0..segs {
            let i0 = base + r * stride + s;
            let i1 = i0 + 1;
            let i2 = i0 + stride;
            let i3 = i2 + 1;
            indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
        }
    }
}
