//! The fork's enhancement switches (`docs/METHOD.md`, "This is a fork"). Each is an environment
//! variable read once and off when unset, so a default run draws the reference's frame. They are
//! not CVars: benilla's CVar table is the 1.12.1 surface every addon reads.

use std::sync::OnceLock;

fn on(cell: &'static OnceLock<bool>, var: &str) -> bool {
    *cell.get_or_init(|| std::env::var(var).is_ok_and(|v| v != "0" && !v.is_empty()))
}

/// `WOW_ENH_A2C=1`: alpha-tested batches hand multisampling a coverage mask in place of a hard
/// discard, so cutout edges (leaves, grass, fences) are anti-aliased like geometry edges. The
/// reference tests alpha per pixel (ALPHAREF), which multisampling cannot smooth. Inert at one
/// sample.
pub fn cutout_coverage() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on(&ON, "WOW_ENH_A2C")
}

/// `WOW_ENH_PIXEL_LIGHT=1`: the terrain, model and static-world light sums run per pixel on the
/// interpolated normal, where the reference lights per vertex and interpolates the clamped colour
/// (GL T&L, `Model2.bls`'s `oD0`). Point lights and the terrain sheen gain their true shape; the
/// sun's diffuse hardly moves, being near linear in the normal.
pub fn pixel_light() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on(&ON, "WOW_ENH_PIXEL_LIGHT") || sun_shadows() || bump().is_some()
}

/// `WOW_ENH_SPECULAR=1`: a sun highlight on the static world, which the reference gives the
/// ground alone (`terrainp_s.bls`'s sheen): the same law, row-9 colour and exponent, on the
/// normal [`bump`] tilts, so it needs that switch and does nothing without it. The value is its
/// strength, 0 to 1, from `WOW_ENH_SPECULAR_STRENGTH` (0.35 when unset).
pub fn specular() -> Option<f32> {
    static V: OnceLock<Option<f32>> = OnceLock::new();
    static ON: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| {
        (on(&ON, "WOW_ENH_SPECULAR") && bump().is_some()).then(|| {
            std::env::var("WOW_ENH_SPECULAR_STRENGTH")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .map_or(0.35, |v| v.clamp(0.0, 1.0))
        })
    })
}

/// `WOW_ENH_BUMP=1`: relief on the ground and the static world from each texel's own brightness,
/// the stand-in for normal maps the 1.12 textures do not have. Characters and creatures are left
/// smooth: painted skin and cloth emboss badly. Implies [`pixel_light`], whose normal it tilts.
/// The value is its strength, 0 to 3, from `WOW_ENH_BUMP_STRENGTH` (1.0 when unset).
pub fn bump() -> Option<f32> {
    static V: OnceLock<Option<f32>> = OnceLock::new();
    static ON: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| {
        on(&ON, "WOW_ENH_BUMP").then(|| {
            std::env::var("WOW_ENH_BUMP_STRENGTH")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .map_or(1.0, |v| v.clamp(0.0, 3.0))
        })
    })
}

/// `WOW_ENH_SUN_SHADOW=1`: a shadow map from the sun feeds the reference's own shadow laws, where
/// the reference has only the baked MCSH bit per terrain texel and a shade byte per model: terrain
/// takes `terrainp_s.bls`'s shadowed combine, an M2 the shadowed intensity of its `Model2.bls`
/// lobe, the FFP lanes lose the sun's diffuse. Implies [`pixel_light`], which carries the term.
pub fn sun_shadows() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on(&ON, "WOW_ENH_SUN_SHADOW")
}

fn unit(cell: &'static OnceLock<f32>, var: &str) -> f32 {
    *cell.get_or_init(|| {
        std::env::var(var)
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .map_or(1.0, |v| v.clamp(0.0, 1.0))
    })
}

/// `WOW_ENH_SHADOW_STRENGTH=<0..1>`: how much of the sun a shadow takes away, 1 when unset. The
/// reference's shadow laws remove the whole sun term, which reads dark under a dense canopy.
pub fn shadow_strength() -> f32 {
    static V: OnceLock<f32> = OnceLock::new();
    unit(&V, "WOW_ENH_SHADOW_STRENGTH")
}

/// `WOW_ENH_SHADOW_WATER=<0..1>`: the same on liquid, as a share of [`shadow_strength`], 1 when
/// unset. Water has no shadow law in the reference to soften the step from lit to shaded.
pub fn shadow_water() -> f32 {
    static V: OnceLock<f32> = OnceLock::new();
    unit(&V, "WOW_ENH_SHADOW_WATER")
}

/// `WOW_ENH_SHADOW_NIGHT=1`: shadows stay at night. Unset, they fade out with the sun's own day
/// envelope and the reference's baked shade returns, though the reference keeps lighting from its
/// sun direction around the clock.
pub fn shadow_night() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on(&ON, "WOW_ENH_SHADOW_NIGHT")
}

/// The colour grade's two amounts, see [`grade`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grade {
    /// How far each channel moves onto an S-curve, 0 (none) to 1.
    pub contrast: f32,
    /// The distance from grey, 1 unchanged, 0 greyscale, up to 2.
    pub saturation: f32,
}

/// `WOW_ENH_GRADE=1`: a contrast curve and a saturation scale on the final frame, where the
/// reference shows the scene's bytes as lit. `WOW_ENH_GRADE_CONTRAST=<0..1>` (0.25 when unset)
/// and `WOW_ENH_GRADE_SATURATION=<0..2>` (1.15 when unset) tune it.
pub fn grade() -> Option<Grade> {
    static V: OnceLock<Option<Grade>> = OnceLock::new();
    static ON: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| {
        let amount = |var: &str, default: f32, max: f32| {
            std::env::var(var)
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .map_or(default, |v| v.clamp(0.0, max))
        };
        on(&ON, "WOW_ENH_GRADE").then(|| Grade {
            contrast: amount("WOW_ENH_GRADE_CONTRAST", 0.25, 1.0),
            saturation: amount("WOW_ENH_GRADE_SATURATION", 1.15, 2.0),
        })
    })
}

/// `WOW_ENH_SHAFTS=1`: sunlight scattered in the air, marched against the sun's shadow map, so
/// shade shows as shafts looking towards the sun. Needs [`sun_shadows`]. The value is its
/// strength, 0 to 2, from `WOW_ENH_SHAFTS_STRENGTH` (0.7 when unset).
pub fn light_shafts() -> Option<f32> {
    static V: OnceLock<Option<f32>> = OnceLock::new();
    static ON: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| {
        on(&ON, "WOW_ENH_SHAFTS").then(|| {
            std::env::var("WOW_ENH_SHAFTS_STRENGTH")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .map_or(0.7, |v| v.clamp(0.0, 2.0))
        })
    })
}

/// `WOW_ENH_WATER_REFLECT=1`: water mirrors what the camera already drew, by marching each
/// pixel's reflected ray across a copy of the opaque scene; the reference's water reflects
/// nothing. The value is its strength, 0 to 1, from `WOW_ENH_WATER_REFLECT_STRENGTH` (1.0 when
/// unset).
pub fn water_reflections() -> Option<f32> {
    static V: OnceLock<Option<f32>> = OnceLock::new();
    static ON: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| {
        on(&ON, "WOW_ENH_WATER_REFLECT").then(|| {
            std::env::var("WOW_ENH_WATER_REFLECT_STRENGTH")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .map_or(1.0, |v| v.clamp(0.0, 1.0))
        })
    })
}

/// `WOW_ENH_AO=1`: screen-space ambient occlusion on the opaque world, which the reference lacks:
/// creases, corners and the ground under objects darken. The value is its strength, 0 to 1, from
/// `WOW_ENH_AO_STRENGTH` (0.7 when unset).
pub fn ambient_occlusion() -> Option<f32> {
    static V: OnceLock<Option<f32>> = OnceLock::new();
    static ON: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| {
        on(&ON, "WOW_ENH_AO").then(|| {
            std::env::var("WOW_ENH_AO_STRENGTH")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .map_or(0.7, |v| v.clamp(0.0, 1.0))
        })
    })
}

/// `WOW_ENH_AO_DEBUG=1`: the occlusion factor replaces the opaque scene's colour, the instrument
/// for what the pass gathered.
pub fn ambient_occlusion_debug() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on(&ON, "WOW_ENH_AO_DEBUG")
}

/// `WOW_ENH_SHADOW_DEBUG=1`: terrain draws the sun's visibility as grey, the instrument for what
/// the shadow map holds.
pub fn shadow_debug() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on(&ON, "WOW_ENH_SHADOW_DEBUG")
}

/// The generated-maps handshake (`docs/ENHANCED_ASSETS.md`): with [`texture_pack`] naming a dir
/// and [`bump`] on, the pack's `<stem>_n.png` material maps replace the bump's brightness guess
/// on the surfaces they cover, and under [`specular`] the roughness baked into their alpha
/// replaces the gloss guess the same way. No switch of its own: the pack brings the maps, the
/// bump knob turns relief on and scales it.
pub fn normal_maps() -> bool {
    bump().is_some() && texture_pack().is_some()
}

/// `WOW_ENH_SANDSTORM=1`: sand weather's grains become one coherent streaming storm — a shared
/// wind with traveling curl-noise eddies, gust surges and velocity-stretched grains — where the
/// reference spawns each grain alone with no shared flow. The reference grain pool stops drawing;
/// the sand mist and its laws stay. The value scales the grain budget, 0 to 4, from
/// `WOW_ENH_SANDSTORM_DENSITY` (1.0 when unset).
pub fn sandstorm() -> Option<f32> {
    static V: OnceLock<Option<f32>> = OnceLock::new();
    static ON: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| {
        on(&ON, "WOW_ENH_SANDSTORM").then(|| {
            std::env::var("WOW_ENH_SANDSTORM_DENSITY")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .map_or(1.0, |v| v.clamp(0.0, 4.0))
        })
    })
}

/// `WOW_ENH_TEXTURE_PACK=<dir>`: a texture present under `<dir>` as a PNG at its archive path
/// (`Tileset/Durotar/DurotarDirt.png`) loads in place of the install's BLP, on both read routes
/// (`docs/ENHANCED_ASSETS.md`, "The override"). Unset or empty, no pack path is ever probed.
pub fn texture_pack() -> Option<&'static std::path::Path> {
    static V: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    V.get_or_init(|| {
        std::env::var("WOW_ENH_TEXTURE_PACK")
            .ok()
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
    })
    .as_deref()
}
