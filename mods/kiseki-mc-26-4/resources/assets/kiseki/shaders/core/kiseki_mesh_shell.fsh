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
layout(location = 6) in vec4 beamAlongLen;

layout(location = 0) out vec4 fragColor;

vec3 rainbow_palette(float t) {
    vec3 phase = vec3(0.0, 2.0943951, 4.1887902);
    return 0.55 + 0.45 * cos(6.2831853 * t + phase);
}

// Slight saturation lift so Touhou bullet colors stay jewel-like against MC sky.
vec3 boost_vivid(vec3 c, float gain) {
    float luma = dot(c, vec3(0.2126, 0.7152, 0.0722));
    vec3 sat = mix(vec3(luma), c, 1.22);
    return clamp(sat, vec3(0.0), vec3(1.0)) * gain;
}

void main() {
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
    float ndotv = clamp(abs(dot(n, v)), 0.0, 1.0);
    float vis = vertexColor.a * fog_factor;

    // 3D Volumetric Radiant Energy Lasers (`telegraph`, `beam_solid`, `beam_laser`, `beam_rainbow`)
    // Single-sided (`dot(n, v) > 0.0` outside, `-dot(n, v) > 0.0` when camera is inside the beam)
    // so both external viewers and first-person casters see a solid radiant beam with zero hollow-tube artifact!
    if (styleTag >= 0.65) {
        float inside_beam = beamAlongLen.w;
        float facing = inside_beam > 0.5 ? -dot(n, v) : dot(n, v);
        if (facing <= 0.0) {
            discard;
        }
        float sim_time = GameTime * 1200.0;
        float along = beamAlongLen.x;
        float half_len = beamAlongLen.y;

        if (styleTag < 0.74) {
            // Telegraph warning line (预告线): crisp pulsing radiant laser sight
            float edge_soft = smoothstep(0.0, inside_beam > 0.5 ? 0.06 : 0.22, facing);
            float pulse = 0.78 + 0.22 * sin(sim_time * 24.0);
            float core = pow(facing, inside_beam > 0.5 ? 1.2 : 2.0) * edge_soft;
            float aura = pow(facing, 0.85) * edge_soft;
            vec3 rgb = (boost_vivid(vertexColor.rgb, 1.15) * aura * pulse + vec3(core * 1.2)) * vis;
            if (max(rgb.r, max(rgb.g, rgb.b)) <= 0.003) {
                discard;
            }
            fragColor = vec4(rgb, clamp(core * 0.55 * vis, 0.0, 0.65));
            return;
        }

        // Solid-light radial profile:
        // - `core_solid`: dense pure-white plasma spine (`facing > 0.55`)
        // - `body_solid`: vivid saturated beam body (`facing > 0.22`)
        // - `outer_bloom`: soft feathered glow fading cleanly to 0 at grazing edge
        // Inside the beam (first-person caster view), soften grazing fade so the surrounding
        // plasma tunnel stays vivid while looking downrange toward the blazing far core.
        float edge_feather = smoothstep(0.0, inside_beam > 0.5 ? 0.08 : 0.22, facing);
        float core_solid = smoothstep(0.50, 0.86, facing);
        float body_solid = smoothstep(0.14, 0.62, facing);
        if (inside_beam > 0.5) {
            body_solid = max(body_solid, 0.42 * edge_feather);
        }
        float outer_bloom = pow(facing, inside_beam > 0.5 ? 0.85 : 1.35) * edge_feather;

        // Keep BOTH rounded 3D hemisphere caps fully lit (never zero out `along == 0` or `1`,
        // which would slice off the hemisphere ends and make the beam look like a cut pipe!).
        // The hemisphere normals naturally feather `facing = dot(n, v)` to 0 at the tips.
        float cap_mod = 1.0;
        vec3 sheath_rgb = boost_vivid(vertexColor.rgb, 1.35);
        float flare = exp(-along * along * 60.0) * 0.35 * edge_feather;

        if (styleTag > 0.88) {
            // Master Spark: flowing rainbow prism bands + swirling helical plasma ribbons
            float angle = beamAlongLen.z;
            float band = along * half_len * 0.08 - sim_time * 1.35 + facing * 0.30;
            float helix = 0.86 + 0.24 * sin(angle * 3.0 + along * half_len * 1.2 - sim_time * 34.0);
            sheath_rgb = boost_vivid(vertexColor.rgb * rainbow_palette(band), 1.48);
            cap_mod = helix;
            flare = exp(-along * along * 32.0) * 0.65 * edge_feather;
        } else {
            cap_mod = 0.94 + 0.08 * sin(along * half_len * 1.6 - sim_time * 24.0);
        }

        // Blend from vivid colored energy body into blazing white-hot plasma center
        vec3 beam_rgb = mix(sheath_rgb * (outer_bloom * 0.95 + body_solid * 0.85), vec3(1.35), core_solid);
        vec3 out_rgb = (beam_rgb + vec3(flare)) * cap_mod * vis;
        // Keep colored outer sheath purely additive (`alpha = 0`) so overlapping lasers never
        // darken missing RGB channels on top of a white beam, while the white-hot core keeps
        // enough opacity to read crisply against bright daytime skies.
        float out_alpha = clamp(core_solid * 0.55 * edge_feather * vis, 0.0, 0.55);
        if (max(out_alpha, max(out_rgb.r, max(out_rgb.g, out_rgb.b))) <= 0.003) {
            discard;
        }
        fragColor = vec4(out_rgb, out_alpha);
        return;
    }

    // Front-face only for closed 3D bullet meshes to prevent back-face alpha self-overlap shimmer.
    float bullet_facing = dot(n, v);
    if (bullet_facing <= 0.0) {
        discard;
    }
    float front_ndotv = clamp(bullet_facing, 0.0, 1.0);
    float shell_aa = smoothstep(0.0, 0.14, front_ndotv);

    // Luminous Light Orb (`orb_glow` / 光玉・大玉): wide, dreamy Touhou energy halo
    if (styleTag > 0.15 && styleTag < 0.38) {
        float aura = (pow(1.0 - front_ndotv, 1.25) * 0.88 + 0.18) * shell_aa;
        vec3 vivid = boost_vivid(vertexColor.rgb, 1.35);
        vec3 out_rgb = vivid * aura * 0.92 * vis;
        float out_alpha = clamp(aura * 0.44 * vis, 0.0, 0.72);
        if (max(out_alpha, max(out_rgb.r, max(out_rgb.g, out_rgb.b))) <= 0.003) {
            discard;
        }
        fragColor = vec4(out_rgb, out_alpha);
        return;
    }

    // THKaguyaMod x DanmakuCore Dual-Shell Jewel Rim:
    // - Premultiplied alpha gives BOTH daytime sky contrast (via `out_alpha` at rim)
    //   AND nighttime luminous magic bloom (via `out_rgb` > `out_alpha` Fresnel glow).
    // - Center facing camera stays crystal-clear so the snow-white 3D core pops cleanly.
    float rim = smoothstep(0.84, 0.18, front_ndotv) * shell_aa;
    float fresnel = pow(1.0 - front_ndotv, 2.1) * shell_aa;
    float glass_tint = 0.08 * (1.0 - rim);
    vec3 vivid = boost_vivid(vertexColor.rgb, 1.32);

    vec3 out_rgb = vivid * (rim * 1.05 + fresnel * 0.58 + glass_tint) * vis;
    float out_alpha = clamp((rim * 0.82 + glass_tint) * vis, 0.0, 0.90);
    if (max(out_alpha, max(out_rgb.r, max(out_rgb.g, out_rgb.b))) <= 0.003) {
        discard;
    }
    fragColor = vec4(out_rgb, out_alpha);
}
