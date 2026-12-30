#version 330
#extension GL_ARB_separate_shader_objects : require

#include <minecraft:fog.glsl>
#include <minecraft:globals.glsl>

layout(location = 0) in vec2 localUv;
layout(location = 1) in vec4 vertexColor;
layout(location = 2) in vec2 materialMeta;
layout(location = 3) in float sphericalVertexDistance;
layout(location = 4) in float cylindricalVertexDistance;

layout(location = 0) out vec4 fragColor;

vec2 rotate2d(vec2 p, float angle) {
    float c = cos(angle);
    float s = sin(angle);
    return vec2(p.x * c - p.y * s, p.x * s + p.y * c);
}

// Exact 2D signed distance to a regular 5-point star (Inigo Quilez)
float sd_star5(vec2 p_in, float r, float rf) {
    vec2 k1 = vec2(0.809016994375, -0.587785252292);
    vec2 k2 = vec2(-k1.x, k1.y);
    vec2 p = vec2(abs(p_in.x), p_in.y);
    p -= 2.0 * max(dot(k1, p), 0.0) * k1;
    p -= 2.0 * max(dot(k2, p), 0.0) * k2;
    p.x = abs(p.x);
    p.y -= r;
    vec2 ba = rf * vec2(-k1.y, k1.x) - vec2(0.0, 1.0);
    float h = clamp(dot(p, ba) / dot(ba, ba), 0.0, r);
    return length(p - ba * h) * sign(p.y * ba.x - p.x * ba.y);
}

float sd_diamond(vec2 p_in, float r) {
    vec2 p = abs(p_in);
    return (p.x * 1.35 + p.y * 0.85) - r;
}

float sd_sparkle4(vec2 p_in, float r) {
    vec2 p = abs(p_in);
    return (pow(max(p.x, 1e-5), 0.55) + pow(max(p.y, 1e-5), 0.55) - pow(r, 0.55)) * 0.55;
}

float sd_rice(vec2 p_in) {
    vec2 p = vec2(p_in.x * 1.95, p_in.y * 1.05);
    vec2 q = vec2(p.x / max(1.0 - 0.28 * p.y, 0.45), p.y);
    return length(q) - 0.68;
}

float sd_amulet(vec2 p_in) {
    vec2 b = vec2(0.42, 0.68);
    vec2 d = abs(p_in) - b;
    return length(max(d, vec2(0.0))) + min(max(d.x, d.y), 0.0) - 0.06;
}

float sd_butterfly(vec2 p_in) {
    vec2 p = vec2(abs(p_in.x), p_in.y);
    float upper = length((p - vec2(0.34, 0.24)) * vec2(1.05, 1.35)) - 0.38;
    float lower = length((p - vec2(0.24, -0.26)) * vec2(1.25, 1.20)) - 0.28;
    float body = length(vec2(p.x * 3.2, p.y * 1.15)) - 0.42;
    return min(min(upper, lower), body);
}

float sd_heart(vec2 p_in) {
    vec2 p = vec2(abs(p_in.x), p_in.y * 0.95 + 0.48) * 0.92;
    if (p.y + p.x > 1.0) {
        return sqrt(dot(p - vec2(0.25, 0.75), p - vec2(0.25, 0.75))) - 0.35355339;
    }
    float d1 = dot(p - vec2(0.0, 1.0), p - vec2(0.0, 1.0));
    float m = 0.5 * max(p.x + p.y, 0.0);
    float d2 = dot(p - vec2(m, m), p - vec2(m, m));
    return sqrt(min(d1, d2)) * sign(p.x - p.y);
}

float sd_crescent(vec2 p_in) {
    float outer = length(p_in - vec2(0.0, -0.05)) - 0.72;
    float inner = length(p_in - vec2(0.0, -0.34)) - 0.62;
    return max(outer, -inner);
}

vec3 rainbow_palette(float t) {
    vec3 phase = vec3(0.0, 2.0943951, 4.1887902);
    return 0.55 + 0.45 * cos(6.2831853 * t + phase);
}

void main() {
    float sim_time = GameTime * 1200.0;
    int atlas = int(materialMeta.x + 0.5);
    float glow_boost = max(materialMeta.y, 1.2);
    float fog_factor = 1.0 - total_fog_value(
        sphericalVertexDistance,
        cylindricalVertexDistance,
        FogEnvironmentalStart,
        FogEnvironmentalEnd,
        FogRenderDistanceStart,
        FogRenderDistanceEnd
    );

    // 3D volumetric beams / lasers (`beam_rainbow`, `beam_laser`, `beam_solid`)
    if (atlas == 6 || atlas == 7 || atlas == 8) {
        float along = clamp(localUv.x * 0.5 + 0.5, 0.0, 1.0);
        float dist = abs(localUv.y);
        float cap_fade = smoothstep(0.0, 0.04, along) * (1.0 - smoothstep(0.90, 1.0, along));
        float core = exp(-dist * dist * 16.0) * cap_fade;
        float body = exp(-dist * dist * 4.5) * cap_fade;
        float halo = exp(-dist * dist * 1.4) * 0.45 * cap_fade;
        vec3 tint = vertexColor.rgb;
        if (atlas == 6) {
            tint *= rainbow_palette(localUv.y * 0.65 + localUv.x * 0.15 - sim_time * 1.2);
        }
        float vis = vertexColor.a * fog_factor;
        vec3 out_rgb = (tint * (halo + body * clamp(glow_boost, 1.0, 1.6)) + vec3(core * 1.15)) * vis;
        if (max(out_rgb.r, max(out_rgb.g, out_rgb.b)) <= 0.002) {
            discard;
        }
        fragColor = vec4(out_rgb, 0.0);
        return;
    }

    float r2 = dot(localUv, localUv);
    if (r2 > 1.0) {
        discard;
    }

    float core = 0.0;
    float halo = 0.0;
    float white_hot = 0.0;

    // Distance-adaptive fast path: skip expensive per-pixel SDF & trig rotation for tiny distant billboards.
    if (sphericalVertexDistance > 48.0) {
        core = smoothstep(0.75, 0.50, r2);
        white_hot = smoothstep(0.30, 0.10, r2);
        halo = (1.0 - r2) * 0.42;
    } else if (atlas == 2) {
        vec2 p = rotate2d(localUv, sim_time * 2.4);
        float d = sd_star5(p, 0.76, 0.44);
        core = smoothstep(0.06, -0.04, d);
        white_hot = smoothstep(-0.08, -0.26, d);
        halo = exp(-max(d, 0.0) * 6.0) * 0.52;
    } else if (atlas == 3) {
        vec2 p = rotate2d(localUv, sim_time * 1.1);
        float d = sd_diamond(p, 0.68);
        core = smoothstep(0.05, -0.04, d);
        white_hot = smoothstep(-0.12, -0.32, d);
        halo = exp(-max(d, 0.0) * 6.5) * 0.46;
    } else if (atlas == 4) {
        float d = abs(sqrt(r2) - 0.54) - 0.11;
        core = smoothstep(0.05, -0.03, d);
        white_hot = smoothstep(-0.01, -0.07, d) * 0.8;
        halo = exp(-max(d, 0.0) * 7.0) * 0.45;
    } else if (atlas == 5) {
        vec2 p = rotate2d(localUv, sim_time * 1.8);
        float d = sd_sparkle4(p, 0.72);
        core = smoothstep(0.06, -0.04, d);
        white_hot = smoothstep(-0.10, -0.28, d);
        halo = exp(-max(d, 0.0) * 6.0) * 0.50;
    } else if (atlas == 9) {
        float d = sd_rice(localUv);
        core = smoothstep(0.06, -0.05, d);
        white_hot = smoothstep(-0.12, -0.36, d);
        halo = exp(-max(d, 0.0) * 6.5) * 0.48;
    } else if (atlas == 10) {
        float d = sd_amulet(localUv);
        core = smoothstep(0.05, -0.03, d);
        float seal = smoothstep(0.04, -0.02, abs(d + 0.14) - 0.025);
        white_hot = max(smoothstep(-0.14, -0.30, d) * 0.72, seal * 0.65);
        halo = exp(-max(d, 0.0) * 7.0) * 0.44;
    } else if (atlas == 11) {
        float d = sd_butterfly(localUv);
        core = smoothstep(0.05, -0.04, d);
        white_hot = smoothstep(-0.08, -0.22, d) * 0.85;
        halo = exp(-max(d, 0.0) * 6.2) * 0.52;
    } else if (atlas == 12) {
        float d = sd_heart(localUv);
        core = smoothstep(0.05, -0.04, d);
        white_hot = smoothstep(-0.08, -0.24, d) * 0.80;
        halo = exp(-max(d, 0.0) * 6.0) * 0.50;
    } else if (atlas == 13) {
        float d = sd_crescent(localUv);
        core = smoothstep(0.05, -0.04, d);
        white_hot = smoothstep(-0.05, -0.18, d) * 0.90;
        halo = exp(-max(d, 0.0) * 6.5) * 0.54;
    } else if (atlas == 1) {
        float r = sqrt(r2);
        float edge = smoothstep(1.0, 0.72, r);
        core = exp(-r2 * 2.35) * edge;
        white_hot = exp(-r2 * 6.2) * edge;
        halo = exp(-r2 * 1.25) * 0.56 * edge;
    } else {
        float r = sqrt(r2);
        core = smoothstep(0.72, 0.64, r);
        white_hot = smoothstep(0.49, 0.34, r);
        halo = exp(-max(r - 0.64, 0.0) * 6.8) * 0.48 * smoothstep(1.0, 0.82, r);
    }

    float vis = vertexColor.a * fog_factor;
    vec3 body_tint = vertexColor.rgb * clamp(glow_boost, 1.0, 1.45);
    vec3 body_rgb = mix(body_tint, vec3(1.0), clamp(white_hot, 0.0, 1.0));
    vec3 out_rgb = (body_rgb * core + vertexColor.rgb * (halo * 0.88)) * vis;
    float out_alpha = clamp(core * vis, 0.0, 1.0);
    if (max(out_alpha, max(out_rgb.r, max(out_rgb.g, out_rgb.b))) <= 0.002) {
        discard;
    }
    fragColor = vec4(out_rgb, out_alpha);
}
