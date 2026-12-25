//! Built-in 3D showcase `.dmk` spell card automatically seeded into `config/kiseki/spells/demo.dmk`.

/// Stable spell name for the built-in showcase spell card.
pub const DEMO_SPELL_NAME: &str = "demo";

/// Built-in 3D glowing danmaku showcase spell card using Studio's procedural Touhou SDF assets.
pub const DEMO_SPELL_DMK: &str = r#"
import asset { orb_glow, star_5, diamond }

shot cyan_helix {
    trajectory: arc(center: (0.0, 0.5, 0.0), radius: 3.5, angle: 0.0, omega: 95.0, vy: 0.45)
    sdf: sphere(0.24)
    lifetime: 6.0
    color: rgb(40, 230, 255)
    emissive: 2.3
    asset: orb_glow
}

shot magenta_star {
    trajectory: linear(origin: (0.0, 1.0, 0.0), vel: (6.5, 0.35, 0.0))
    sdf: sphere(0.24)
    lifetime: 4.5
    color: rgb(255, 55, 145)
    emissive: 2.4
    asset: star_5
}

shot gold_diamond {
    trajectory: accel(origin: (0.0, 1.8, 0.0), vel: (4.8, 1.6, 0.0), acc: (0.0, -0.75, 0.0))
    sdf: sphere(0.26)
    lifetime: 5.0
    color: rgb(255, 210, 65)
    emissive: 2.5
    asset: diamond
}

emitter helix_ring {
    repeat 36 ring(radius: 0.5, phase: 0.0, group: 1, mask: 2): cyan_helix
}

emitter sakura_stars {
    repeat 48 ring(radius: 0.8, phase: 7.5, tilt: 28.0, group: 1, mask: 2): magenta_star
}

emitter solar_crown {
    repeat 40 ring(radius: 0.6, phase: 0.0, tilt: -22.0, group: 1, mask: 2): gold_diamond
}

spell kiseki_mc_demo {
    duration: 10.0

    phase opening {
        emit helix_ring(at: 0.0, repeat: 4, every: 1.4, phase_step: 15.0)
        emit sakura_stars(at: 0.25, repeat: 6, every: 0.85, phase_step: 11.25)
        emit solar_crown(at: 0.6, repeat: 5, every: 1.1, phase_step: 18.0)
    }
}
"#;
