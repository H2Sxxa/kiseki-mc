#version 330
#extension GL_ARB_separate_shader_objects : require

#include <minecraft:fog.glsl>
#include <minecraft:dynamictransforms.glsl>
#include <minecraft:projection.glsl>

layout(location = 0) in vec3 Position;
layout(location = 1) in vec2 UV0;
layout(location = 2) in vec4 Color;
layout(location = 3) in ivec2 UV2;

layout(location = 0) out vec2 localUv;
layout(location = 1) out vec4 vertexColor;
layout(location = 2) out vec2 materialMeta;
layout(location = 3) out float sphericalVertexDistance;
layout(location = 4) out float cylindricalVertexDistance;

void main() {
    gl_Position = ProjMat * ModelViewMat * vec4(Position, 1.0);
    localUv = UV0;
    vertexColor = Color;
    materialMeta = vec2(float(UV2.x), float(UV2.y) * 0.01);
    sphericalVertexDistance = fog_spherical_distance(Position);
    cylindricalVertexDistance = fog_cylindrical_distance(Position);
}
