# Example Spellcard Packs (`examples/packs/`)

Reference Minecraft 26.4+ data packs and resource packs demonstrating `.dmk` spell authoring, triggers (`on time`, `homing`, `on wall_hit: reflect`), per-shot `spin`, and File-as-Asset custom textures (`*.png`, `*.quad.png`).

## Layout

```text
examples/packs/
├── thkaguyamod/
│   ├── datapack/        # 36 Touhou spellcard .dmk patterns (namespace: thkaguyamod)
│   └── resourcepack/    # magic_circle.quad.png (3D spinning magic circle)
└── gensokyo_ontology/
    ├── datapack/        # 11 Touhou spellcard .dmk patterns (namespace: gensokyo_ontology)
    └── resourcepack/    # fake_lunar.png (billboard fake moon for hell_eclipse)
```

## Installation

1. **Data packs** (server / singleplayer world):
   - Copy `examples/packs/<pack>/datapack` into `<world>/datapacks/<pack>` (rename the folder from `datapack` to `<pack>` so packs don't overwrite each other).
   - Run `/reload` or `/kiseki reload` in-game.
   - *Multiplayer note*: Data packs only need to be installed on the server—Kiseki MC automatically syncs compiled patterns to connected clients.
2. **Resource packs** (client, optional):
   - Copy `examples/packs/<pack>/resourcepack` into `.minecraft/resourcepacks/<pack>` and enable it in **Options → Resource Packs**.
   - Without the resource pack, custom assets gracefully fall back to glowing spheres.
3. **Preview in-game**:
   - `/kiseki preview thkaguyamod:satuzin_doll`
   - `/kiseki preview thkaguyamod:miracle_fruit`
   - `/kiseki preview gensokyo_ontology:hell_eclipse`
   - Run `/kiseki` or `/kiseki info` to list all loaded patterns.

## Credits

- `thkaguyamod`: `.dmk` ports inspired by **THKaguyaMod** (Touhou Project fan mod).
- `gensokyo_ontology`: `.dmk` ports inspired by **Gensokyo Ontology (GSKO)**; `fake_lunar.png` texture originates from Gensokyo Ontology.
