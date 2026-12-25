//! Zero-copy camera-relative `DefaultVertexFormat.PARTICLE` billboard emitter for MC 26.4 RenderPearl.
//!
//! Consumes canonical [`ExportInstanceAbi`] records produced by `kiseki-render` (no duplicated
//! trajectory or envelope math in `kiseki-mc`).
//!
//! Layout per vertex (`28` bytes, matching MC 26.4 `DefaultVertexFormat.PARTICLE`):
//! - `Position` (`[f32; 3]`, 12B): camera-relative xyz
//! - `UV0`      (`[f32; 2]`,  8B): local billboard quad coordinates `[-1, 1] x [-1, 1]`
//! - `Color`    (`[u8; 4]`,   4B): normalized linear RGBA8
//! - `UV2`      (`[i16; 2]`,  4B): `[atlas_id, clamp(emissive * 100.0)]` for `kiseki_billboard.fsh`

use kiseki_mc_core::{CameraSnapshot, ExportInstanceAbi, Vec3};

/// Byte size of one `DefaultVertexFormat.PARTICLE` vertex (`12 + 8 + 4 + 4 = 28` bytes).
pub const PARTICLE_VERTEX_BYTES: usize = 28;

/// Number of vertices emitted per glowing danmaku billboard (2 triangles = 6 vertices).
pub const VERTICES_PER_BILLBOARD: usize = 6;

/// Byte size of one complete billboard (`6 * 28 = 168` bytes).
pub const BYTES_PER_BILLBOARD: usize = PARTICLE_VERTEX_BYTES * VERTICES_PER_BILLBOARD;

/// Maximum billboards emitted in a single transient vertex draw call (`65,536` => `~10.5 MiB`).
pub const MAX_TRANSIENT_BILLBOARDS: usize = 65_536;

/// Emits one `DefaultVertexFormat.PARTICLE` billboard (`168` bytes) from a canonical
/// [`ExportInstanceAbi`] record.
#[inline]
pub(crate) fn write_instance_billboard(
    inst: &ExportInstanceAbi,
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    rgba: [u8; 4],
    atlas_id: i16,
    dst: &mut [u8],
) {
    let [cx, cy, cz, bound_r] = inst.pos_radius;
    let [rx, ry, rz] = cam_right;
    let [ux, uy, uz] = cam_up;
    let emissive_packed = (inst.material_meta[0].clamp(0.0, 320.0) * 100.0) as i16;
    let uv2 = [atlas_id, emissive_packed];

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

    let (bl, br, tr, tl) = if tube_r > 0.0 && half_len > 1e-4 {
        let ax = half_axis[0] / half_len;
        let ay = half_axis[1] / half_len;
        let az = half_axis[2] / half_len;
        let dist = (cx * cx + cy * cy + cz * cz).sqrt().max(1e-4);
        let vx = -cx / dist;
        let vy = -cy / dist;
        let vz = -cz / dist;
        let mut sx = ay * vz - az * vy;
        let mut sy = az * vx - ax * vz;
        let mut sz = ax * vy - ay * vx;
        let slen = (sx * sx + sy * sy + sz * sz).sqrt();
        if slen > 1e-4 {
            sx /= slen;
            sy /= slen;
            sz /= slen;
        } else {
            sx = ux;
            sy = uy;
            sz = uz;
        }
        let pad_r = tube_r.max(0.08) * 1.95;
        let span_x = half_len + pad_r;
        (
            [
                cx - ax * span_x - sx * pad_r,
                cy - ay * span_x - sy * pad_r,
                cz - az * span_x - sz * pad_r,
            ],
            [
                cx + ax * span_x - sx * pad_r,
                cy + ay * span_x - sy * pad_r,
                cz + az * span_x - sz * pad_r,
            ],
            [
                cx + ax * span_x + sx * pad_r,
                cy + ay * span_x + sy * pad_r,
                cz + az * span_x + sz * pad_r,
            ],
            [
                cx - ax * span_x + sx * pad_r,
                cy - ay * span_x + sy * pad_r,
                cz - az * span_x + sz * pad_r,
            ],
        )
    } else {
        let radius = bound_r.max(0.14) * 1.85;
        let (mut fx, mut fy) = (0.0_f32, 1.0_f32);
        if atlas_id >= 9 {
            let px = half_axis[0] * rx + half_axis[1] * ry + half_axis[2] * rz;
            let py = half_axis[0] * ux + half_axis[1] * uy + half_axis[2] * uz;
            let plen = (px * px + py * py).sqrt();
            if plen > 1e-4 {
                fx = px / plen;
                fy = py / plen;
            }
        }
        let r2x = fy;
        let r2y = -fx;
        let quad_pt = |u: f32, v: f32| -> [f32; 3] {
            let rot_x = (r2x * u + fx * v) * radius;
            let rot_y = (r2y * u + fy * v) * radius;
            [
                cx + rx * rot_x + ux * rot_y,
                cy + ry * rot_x + uy * rot_y,
                cz + rz * rot_x + uz * rot_y,
            ]
        };
        (
            quad_pt(-1.0, -1.0),
            quad_pt(1.0, -1.0),
            quad_pt(1.0, 1.0),
            quad_pt(-1.0, 1.0),
        )
    };

    write_vertex(&mut dst[0..28], bl, [-1.0, -1.0], rgba, uv2);
    write_vertex(&mut dst[28..56], br, [1.0, -1.0], rgba, uv2);
    write_vertex(&mut dst[56..84], tr, [1.0, 1.0], rgba, uv2);
    write_vertex(&mut dst[84..112], bl, [-1.0, -1.0], rgba, uv2);
    write_vertex(&mut dst[112..140], tr, [1.0, 1.0], rgba, uv2);
    write_vertex(&mut dst[140..168], tl, [-1.0, 1.0], rgba, uv2);
}

/// Builds a [`CameraSnapshot`] from camera world position and unit basis vectors.
pub fn camera_from_basis(
    pos: Vec3,
    forward: Vec3,
    right: Vec3,
    up: Vec3,
    far: f64,
) -> CameraSnapshot {
    CameraSnapshot {
        position: pos,
        forward,
        right,
        up,
        near: 0.05,
        far: far.max(64.0),
        fov_y_rad: std::f64::consts::FRAC_PI_2,
        aspect: 16.0 / 9.0,
    }
}

#[inline]
fn write_vertex(dst: &mut [u8], pos: [f32; 3], uv0: [f32; 2], rgba: [u8; 4], uv2: [i16; 2]) {
    dst[0..4].copy_from_slice(&pos[0].to_le_bytes());
    dst[4..8].copy_from_slice(&pos[1].to_le_bytes());
    dst[8..12].copy_from_slice(&pos[2].to_le_bytes());
    dst[12..16].copy_from_slice(&uv0[0].to_le_bytes());
    dst[16..20].copy_from_slice(&uv0[1].to_le_bytes());
    dst[20..24].copy_from_slice(&rgba);
    dst[24..26].copy_from_slice(&uv2[0].to_le_bytes());
    dst[26..28].copy_from_slice(&uv2[1].to_le_bytes());
}
