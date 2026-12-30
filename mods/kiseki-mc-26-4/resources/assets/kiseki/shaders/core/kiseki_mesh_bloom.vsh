#version 330
#extension GL_ARB_separate_shader_objects : require

#include <minecraft:fog.glsl>
#include <minecraft:dynamictransforms.glsl>
#include <minecraft:projection.glsl>

// Binding 0 (per-vertex, stepRate = 0)
layout(location = 0) in vec3 LocalPos;
layout(location = 1) in vec3 LocalNormal;
layout(location = 2) in vec2 UV0;

// Binding 1 (per-instance, stepRate = 1)
layout(location = 3) in vec4 InstPosScale;
layout(location = 4) in vec4 InstDirSpin;
layout(location = 5) in vec4 InstColor;
layout(location = 6) in vec3 InstMeta;

layout(location = 0) out vec3 worldNormal;
layout(location = 1) out vec3 viewDir;
layout(location = 2) out vec4 vertexColor;
layout(location = 3) out float styleTag;
layout(location = 4) out float sphericalVertexDistance;
layout(location = 5) out float cylindricalVertexDistance;
layout(location = 6) out vec4 beamData;

mat3 build_flight_basis(vec3 dir, float spin) {
    float dlen = length(dir);
    vec3 fwd = dlen > 1e-4 ? (dir / dlen) : vec3(0.0, 0.0, 1.0);
    vec3 ref_up = abs(fwd.y) > 0.96 ? vec3(1.0, 0.0, 0.0) : vec3(0.0, 1.0, 0.0);
    vec3 right = normalize(cross(ref_up, fwd));
    vec3 up = normalize(cross(fwd, right));
    if (abs(spin) > 1e-4) {
        float s = sin(spin);
        float c = cos(spin);
        vec3 r2 = right * c + up * s;
        vec3 u2 = up * c - right * s;
        right = r2;
        up = u2;
    }
    return mat3(right, up, fwd);
}

void main() {
    float style = InstMeta.z;
    float shell_scale = InstMeta.y;
    float base_r = InstPosScale.w * shell_scale;
    if (InstColor.a <= 0.004 || base_r <= 1e-4) {
        gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
        return;
    }
    vec3 world_offset;
    vec3 wn;
    vec4 bdata = vec4(0.5, 1.0, 0.0, 0.0);
    float bloom_vis = 1.0;

    if (style >= 0.65) {
        // Wide volumetric bloom envelope around lasers & Master Spark
        mat3 basis = build_flight_basis(InstDirSpin.xyz, 0.0);
        float half_len = InstDirSpin.w;
        float bloom_mult = style > 0.88 ? 2.45 : (style < 0.74 ? 2.0 : 2.15);
        float r = base_r * bloom_mult;
        float spine_z = clamp(LocalPos.z, -1.0, 1.0);
        float cap_z = LocalPos.z - spine_z;
        float along = clamp(0.5 * spine_z + 0.5, 0.0, 1.0);
        float flare_profile = style > 0.88
            ? (mix(0.55, 1.0, smoothstep(0.0, 0.08, along))
                * (1.0 + 0.24 * along)
                * mix(1.0, 0.78, smoothstep(0.92, 1.0, along)))
            : 1.0;
        float eff_r = r * flare_profile;
        vec3 local_3d = vec3(LocalPos.x * eff_r, LocalPos.y * eff_r, spine_z * half_len + cap_z * eff_r);
        world_offset = basis * local_3d;
        wn = normalize(basis * LocalNormal);
        float angle = atan(LocalPos.y, LocalPos.x);

        vec3 fwd = basis[2];
        vec3 cam_rel = -InstPosScale.xyz;
        float cam_proj = clamp(dot(cam_rel, fwd), -half_len, half_len);
        float cam_dist = length(cam_rel - fwd * cam_proj);
        float cam_along = clamp(0.5 * (cam_proj / max(half_len, 1e-4)) + 0.5, 0.0, 1.0);
        float cam_flare = style > 0.88
            ? (mix(0.55, 1.0, smoothstep(0.0, 0.08, cam_along))
                * (1.0 + 0.24 * cam_along)
                * mix(1.0, 0.78, smoothstep(0.92, 1.0, cam_along)))
            : 1.0;
        float inside_bloom = cam_dist < (r * cam_flare * 1.04) ? 1.0 : 0.0;
        bdata = vec4(along, half_len, angle, inside_bloom);
    } else {
        // Angular-size adaptive bloom culling & close-up fill-rate clamp:
        // - Cull sub-4px distant bullets before rasterization (zero bloom overdraw & no white-soup blowout).
        // - Smoothly taper bloom expansion for point-blank giant orbs so single bullets never saturate fill-rate.
        float cam_dist = length(InstPosScale.xyz);
        float ang = base_r / max(cam_dist, 0.25);
        if (ang < 0.0045) {
            gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
            return;
        }
        bloom_vis = smoothstep(0.0045, 0.011, ang);
        float base_mult = (style > 0.15 && style < 0.38) ? 2.05 : 1.65;
        float close_clamp = 1.0 - smoothstep(0.22, 0.65, ang);
        float halo_mult = mix(1.18, base_mult, close_clamp);

        mat3 basis = build_flight_basis(InstDirSpin.xyz, InstDirSpin.w);
        float r = base_r * mix(1.0, halo_mult, bloom_vis);
        world_offset = basis * (LocalPos * r);
        wn = normalize(basis * LocalNormal);
    }

    vec3 world_rel = InstPosScale.xyz + world_offset;
    gl_Position = ProjMat * ModelViewMat * vec4(world_rel, 1.0);
    worldNormal = wn;
    float dist = length(world_rel);
    viewDir = dist > 1e-4 ? (-world_rel / dist) : vec3(0.0, 0.0, 1.0);
    vertexColor = vec4(InstColor.rgb, InstColor.a * bloom_vis);
    styleTag = style;
    sphericalVertexDistance = fog_spherical_distance(world_rel);
    cylindricalVertexDistance = fog_cylindrical_distance(world_rel);
    beamData = bdata;
}
