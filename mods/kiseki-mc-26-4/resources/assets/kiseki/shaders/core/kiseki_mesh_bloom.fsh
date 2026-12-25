#version 330
#extension GL_ARB_separate_shader_objects : require

#include <minecraft:fog.glsl>
#include <minecraft:globals.glsl>

layout(location = 0) in vec3 worldNormal;
layout(location = 1) in vec3 viewDir;
layout(location = 2) in vec4 vertexColor;
layout(location = 3) in float styleTag;
layout(location = 4) in float sphericalVertexDistance;
layout(location = 5) in float cylindricalVertexDistance;
layout(location = 6) in vec4 beamData;

layout(location = 0) out vec4 fragColor;

vec3 rainbow_palette(float t) {
    vec3 phase = vec3(0.0, 2.0943951, 4.1887902);
    return 0.55 + 0.45 * cos(6.2831853 * t + phase);
}

vec3 boost_vivid(vec3 c, float gain) {
    float luma = dot(c, vec3(0.2126, 0.7152, 0.0722));
    vec3 sat = mix(vec3(luma), c, 1.28);
    return clamp(sat, vec3(0.0), vec3(1.0)) * gain;
}

void main() {
    vec3 n = normalize(worldNormal);
    vec3 v = normalize(viewDir);
    float inside_bloom = styleTag >= 0.65 ? beamData.w : 0.0;
    float facing = inside_bloom > 0.5 ? -dot(n, v) : dot(n, v);
    if (facing <= 0.0) {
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
    float vis = vertexColor.a * fog_factor;

    // Pure additive HDR-like volumetric bloom (`alpha = 0.0` in premultiplied alpha):
    // smoothly spills radiant colored light into the surrounding night sky with zero hard edge!
    if (styleTag >= 0.65) {
        float sim_time = GameTime * 1200.0;
        float along = beamData.x;
        float half_len = beamData.y;
        float angle = beamData.z;

        // Smooth Gaussian-like radial falloff vanishing cleanly to 0 at grazing silhouette
        float falloff = inside_bloom > 0.5
            ? (pow(facing, 1.6) * smoothstep(0.0, 0.12, facing) * 0.55)
            : (pow(facing, 2.8) * smoothstep(0.0, 0.25, facing));

        if (styleTag < 0.74) {
            // Telegraph sightline soft glow
            float pulse = 0.75 + 0.25 * sin(sim_time * 24.0);
            vec3 rgb = boost_vivid(vertexColor.rgb, 0.55) * falloff * pulse * vis;
            if (max(rgb.r, max(rgb.g, rgb.b)) <= 0.002) {
                discard;
            }
            fragColor = vec4(rgb, 0.0);
            return;
        }

        vec3 tint = boost_vivid(vertexColor.rgb, 0.65);
        float muzzle_burst = exp(-along * along * 20.0) * pow(facing, 1.9) * 0.55;

        if (styleTag > 0.88) {
            // Master Spark: lush wide rainbow atmospheric bloom + swirling plasma aura + muzzle sun
            float band = along * half_len * 0.08 - sim_time * 1.35 + facing * 0.25;
            float swirl = 0.82 + 0.22 * sin(angle * 3.0 + along * half_len * 1.1 - sim_time * 32.0);
            tint = boost_vivid(vertexColor.rgb * rainbow_palette(band), 0.92) * swirl;
            muzzle_burst = exp(-along * along * 14.0) * pow(facing, 1.8) * 0.90;
        }

        vec3 bloom_rgb = (tint * falloff + vec3(muzzle_burst)) * vis;
        if (max(bloom_rgb.r, max(bloom_rgb.g, bloom_rgb.b)) <= 0.002) {
            discard;
        }
        fragColor = vec4(bloom_rgb, 0.0);
        return;
    }

    // Luminous Touhou magic bloom around all normal bullets (`orb_glow` wider & brighter,
    // standard bullets rich colored halo without blowing out dense curtains into white soup).
    float aura_power = (styleTag > 0.15 && styleTag < 0.38) ? 1.9 : 2.2;
    float aura_gain = (styleTag > 0.15 && styleTag < 0.38) ? 0.72 : 0.50;
    float falloff = pow(facing, aura_power) * smoothstep(0.0, 0.24, facing);
    vec3 bloom_rgb = boost_vivid(vertexColor.rgb, aura_gain) * falloff * vis;
    if (max(bloom_rgb.r, max(bloom_rgb.g, bloom_rgb.b)) <= 0.002) {
        discard;
    }
    fragColor = vec4(bloom_rgb, 0.0);
}
