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
layout(location = 6) in vec3 localPos;

layout(location = 0) out vec4 fragColor;

vec3 rainbow_palette(float t) {
    vec3 phase = vec3(0.0, 2.0943951, 4.1887902);
    return 0.55 + 0.45 * cos(6.2831853 * t + phase);
}

void main() {
    // Volumetric lasers render as pure radiant light in the shell pass (no opaque plastic cylinder).
    if (styleTag >= 0.65) {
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

    vec3 n = normalize(worldNormal);
    vec3 v = normalize(viewDir);
    float facing = dot(n, v);
    if (facing <= 0.0) {
        discard;
    }
    float ndotv = clamp(facing, 0.0, 1.0);

    vec3 base_color = vertexColor.rgb;
    if (styleTag > 0.85) {
        // Animated Master Spark rainbow core tint
        float sim_time = GameTime * 1200.0;
        base_color *= rainbow_palette(ndotv * 0.55 - sim_time * 1.1);
    }

    // THKaguyaMod x DanmakuCore self-luminous snow-white 3D inner core:
    // pure bright white center (never grey/muddy), gentle colored bleed at grazing edges,
    // and subtle directional crystal facet sheen so 3D stars/diamonds gleam as they spin.
    float rim_tint = pow(1.0 - ndotv, 2.4);
    float facet_sheen = 0.96 + 0.04 * max(dot(n, normalize(vec3(0.35, 0.85, 0.40))), 0.0);
    vec3 core_rgb = mix(vec3(1.0), base_color, rim_tint * 0.36) * facet_sheen;

    if (styleTag > 0.04 && styleTag < 0.14) {
        // Touhou Sakuya throwing knife (`knife`): vivid colored crossguard & ring handle,
        // razor-bright pure silver-white steel blade.
        if (localPos.z < -0.22) {
            float ridge = 0.72 + 0.35 * ndotv;
            core_rgb = mix(base_color * 1.15, vec3(1.0), 0.14 * ndotv) * ridge;
        } else {
            core_rgb = mix(vec3(1.0), base_color, rim_tint * 0.16) * facet_sheen;
        }
    } else if (styleTag > 0.15 && styleTag < 0.38) {
        // Luminous light orb (`orb_glow` / 光玉): gentle tinted center blending smoothly into outer aura.
        core_rgb = mix(vec3(0.95), base_color, pow(1.0 - ndotv, 1.35) * 0.62);
    } else if (styleTag >= 0.38 && styleTag < 0.55) {
        // Amulet / Ofuda talisman card (`amulet`): bright paper center with colored rim accent.
        core_rgb = mix(vec3(1.0), base_color * 1.15, pow(1.0 - ndotv, 1.4) * 0.65);
    } else if (styleTag >= 0.55 && styleTag < 0.65) {
        // Touhou butterfly (`butterfly`): snow-white center orb + vivid colored inner ring + soft luminous wings.
        float r = length(localPos.xz);
        if (r < 0.28) {
            core_rgb = vec3(1.0);
        } else if (r < 0.48) {
            float ring_t = smoothstep(0.28, 0.36, r);
            core_rgb = mix(vec3(1.0), base_color * 1.15, ring_t);
        } else {
            float wing_edge = smoothstep(0.48, 0.92, r);
            core_rgb = mix(base_color * 0.78, vec3(0.92, 0.94, 1.0), wing_edge * 0.55 + 0.18 * ndotv);
        }
    } else if (styleTag >= 0.65) {
        // Volumetric 3D laser core: blinding white beam center.
        core_rgb = mix(vec3(1.0), base_color * 1.25, pow(1.0 - ndotv, 3.0) * 0.45);
    }

    // Solid opaque inner core (`depth_write = true`): never write depth on soft semi-transparent
    // grazing pixels (`edge_aa < 1.0`), which would otherwise punch dark translucent cutouts into
    // overlapping bullets behind this core. Smooth outer anti-aliasing is handled by `MESH_SHELL`.
    if (ndotv < 0.14 || vertexColor.a < 0.5 || fog_factor <= 0.01) {
        discard;
    }
    fragColor = vec4(core_rgb * fog_factor, 1.0);
}
