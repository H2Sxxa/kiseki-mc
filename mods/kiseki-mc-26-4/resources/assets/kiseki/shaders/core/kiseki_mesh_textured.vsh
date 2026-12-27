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

layout(location = 0) out vec2 texCoord0;
layout(location = 1) out vec4 vertexColor;
layout(location = 2) out float sphericalVertexDistance;
layout(location = 3) out float cylindricalVertexDistance;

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
    float r = InstPosScale.w * InstMeta.y;
    if (InstMeta.z > 2.5) {
        // `*.quad.png`: 3D world-oriented spinning plane with exact planar UV (magic circles, seals).
        mat3 basis = build_flight_basis(InstDirSpin.xyz, InstDirSpin.w);
        vec3 world_rel = InstPosScale.xyz + basis * (LocalPos * r);
        gl_Position = ProjMat * ModelViewMat * vec4(world_rel, 1.0);
        texCoord0 = vec2(LocalPos.x * 0.5 + 0.5, 0.5 - LocalPos.y * 0.5);
        vertexColor = InstColor;
        sphericalVertexDistance = fog_spherical_distance(world_rel);
        cylindricalVertexDistance = fog_cylindrical_distance(world_rel);
        return;
    }
    if (InstMeta.z > 1.5) {
        // Standalone `.png` billboard sprite: camera-facing quad with exact planar UV.
        vec3 cam_right = vec3(ModelViewMat[0][0], ModelViewMat[1][0], ModelViewMat[2][0]);
        vec3 cam_up = vec3(ModelViewMat[0][1], ModelViewMat[1][1], ModelViewMat[2][1]);
        vec3 world_rel = InstPosScale.xyz + (cam_right * LocalPos.x + cam_up * LocalPos.y) * r;
        gl_Position = ProjMat * ModelViewMat * vec4(world_rel, 1.0);
        texCoord0 = vec2(LocalPos.x * 0.5 + 0.5, 0.5 - LocalPos.y * 0.5);
        vertexColor = InstColor;
        sphericalVertexDistance = fog_spherical_distance(world_rel);
        cylindricalVertexDistance = fog_cylindrical_distance(world_rel);
        return;
    }
    mat3 basis = build_flight_basis(InstDirSpin.xyz, InstDirSpin.w);
    vec3 world_rel = InstPosScale.xyz + basis * (LocalPos * r);
    gl_Position = ProjMat * ModelViewMat * vec4(world_rel, 1.0);
    texCoord0 = UV0;
    vertexColor = InstColor;
    sphericalVertexDistance = fog_spherical_distance(world_rel);
    cylindricalVertexDistance = fog_cylindrical_distance(world_rel);
}
