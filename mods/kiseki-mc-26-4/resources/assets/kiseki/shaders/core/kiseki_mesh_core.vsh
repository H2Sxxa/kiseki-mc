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
layout(location = 6) out vec3 localPos;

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
    float core_scale = InstMeta.x;
    float r = InstPosScale.w * core_scale;

    // Cull volumetric lasers (rendered purely in shell/bloom passes) and invisible/zero-scale
    // instances in clip space before rasterization to eliminate wasted Core fragments.
    if (style >= 0.65 || InstColor.a <= 0.004 || r <= 1e-4) {
        gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
        return;
    }

    mat3 basis = build_flight_basis(InstDirSpin.xyz, InstDirSpin.w);
    vec3 world_offset = basis * (LocalPos * r);
    vec3 wn = normalize(basis * LocalNormal);

    vec3 world_rel = InstPosScale.xyz + world_offset;
    gl_Position = ProjMat * ModelViewMat * vec4(world_rel, 1.0);
    worldNormal = wn;
    float dist = length(world_rel);
    viewDir = dist > 1e-4 ? (-world_rel / dist) : vec3(0.0, 0.0, 1.0);
    vertexColor = InstColor;
    styleTag = style;
    sphericalVertexDistance = fog_spherical_distance(world_rel);
    cylindricalVertexDistance = fog_cylindrical_distance(world_rel);
    localPos = LocalPos;
}
