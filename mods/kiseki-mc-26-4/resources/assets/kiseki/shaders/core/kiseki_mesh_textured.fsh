#version 330
#extension GL_ARB_separate_shader_objects : require

#include <minecraft:fog.glsl>

uniform sampler2D Sampler0;

layout(location = 0) in vec2 texCoord0;
layout(location = 1) in vec4 vertexColor;
layout(location = 2) in float sphericalVertexDistance;
layout(location = 3) in float cylindricalVertexDistance;

layout(location = 0) out vec4 fragColor;

void main() {
    vec4 tex = texture(Sampler0, texCoord0);
    vec4 col = tex * vertexColor;
    if (col.a < 0.10) {
        discard;
    }
    float fog_factor = 1.0 - total_fog_value(
        sphericalVertexDistance,
        cylindricalVertexDistance,
        FogEnvironmentalStart,
        FogEnvironmentalEnd,
        FogRenderDistanceStart,
        FogRenderDistanceEnd
    );
    if (fog_factor <= 0.01) {
        discard;
    }
    // Keep alpha unattenuated by fog so opaque custom sprites (e.g. `fake_lunar.png`) stay solid
    // with `depth_write = true` and cleanly occlude distant MC clouds without turning see-through.
    fragColor = vec4(col.rgb * fog_factor * col.a, col.a);
}
