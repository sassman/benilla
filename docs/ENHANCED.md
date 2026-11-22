# ENHANCED - the fork's iterations

Each iteration stacks one tweak on the last and is a local tag. The shots are rendered game art, so
they are never committed: `scripts/enhanced-shots.sh <name>` writes them to `target/enhanced/`.

- Reshoot a state: `git checkout <tag> && scripts/enhanced-shots.sh <name>` (add `off` for the
  baseline frame of the same build).
- Play a state: `env $(grep -v '^#' scripts/enhanced.env) cargo run --release -p benilla`.
- The frames: a live login, a GM `.tele` to Orgrimmar, Razor Hill and The Crossroads, a parked
  camera, the clock pinned to 13:00.

## Iterations

| Tag | Tweak | Switch | What to look at |
| --- | --- | --- | --- |
| `enhanced-00-baseline` | none | - | the reference frame |
| `enhanced-01-msaa` | 4x multisampling | `WOW_MSAA=4` | silhouettes against the sky; cutout textures stay jagged |
| `enhanced-02-aniso` | 16x anisotropic filtering | `WOW_ANISO=16` | ground and walls seen at a flat angle |
| `enhanced-03-a2c` | cutout edges as multisample coverage | `WOW_ENH_A2C=1` | needles, leaves, grass, fence tops; thin blades get slightly lighter |
| `enhanced-04-pixel-light` | light sums per pixel, not per vertex | `WOW_ENH_PIXEL_LIGHT=1` | torch and fire light on nearby surfaces, the lit side of tree crowns; sunlit ground hardly moves |
| `enhanced-05-sun-shadow` | sun shadows from a cascaded shadow map | `WOW_ENH_SUN_SHADOW=1` | ground under trees and buildings, lit and shaded sides of trunks and props |
| `enhanced-06-skinned-shadow` | rigged models cast the pose they are drawn in | part of `WOW_ENH_SUN_SHADOW` | a character's shadow from above: arms, head, the gap between arm and body |
| `enhanced-07-water-blob` | water takes the sun shadow; the blob shadow goes where the sun shadow replaces it | part of `WOW_ENH_SUN_SHADOW` | water under trees and banks; the ground at a character's feet |
| `enhanced-08-shadow-tuning` | shadows fade out at night; strength knobs | `WOW_ENH_SHADOW_STRENGTH`, `WOW_ENH_SHADOW_WATER` (0..1, default 1), `WOW_ENH_SHADOW_NIGHT=1` | the night frame is the reference's again; shaded ground and water at a lower strength |
| `enhanced-09-static-fast` | static scenery back on its fast path while shadows are on | part of `WOW_ENH_SUN_SHADOW` | nothing: the frame matches iteration 8; CPU time per frame drops |
| `enhanced-10-grade` | a contrast curve and a saturation scale on the final frame | `WOW_ENH_GRADE=1`, `WOW_ENH_GRADE_CONTRAST` (0..1, default 0.25), `WOW_ENH_GRADE_SATURATION` (0..2, default 1.15) | the whole frame: deeper darks, fuller colour; the night gets darker |
| `enhanced-11-ao` | screen-space ambient occlusion on the opaque world | `WOW_ENH_AO=1`, `WOW_ENH_AO_STRENGTH` (0..1, default 0.7) | door frames, beams, where props and characters meet the ground, the base of grass tufts |
| `enhanced-12-shafts` | sunlight scattered in the air, off the sun's shadow map | `WOW_ENH_SHAFTS=1`, `WOW_ENH_SHAFTS_STRENGTH` (0..2, default 0.7); needs `WOW_ENH_SUN_SHADOW` | looking towards the sun under trees: a warm haze the shadows cut into; away from the sun nearly nothing |
| `enhanced-13-bump` | relief on ground and static scenery from the textures' own brightness | `WOW_ENH_BUMP=1`, `WOW_ENH_BUMP_STRENGTH` (0..3, default 1) | roots, cobbles and bark under a light: the painted detail catches it |
| `enhanced-14-reflect` | water mirrors what the camera already drew | `WOW_ENH_WATER_REFLECT=1`, `WOW_ENH_WATER_REFLECT_STRENGTH` (0..1, default 1) | water seen at a flat angle: banks, huts, trunks and sky mirrored, moving with the ripples |
| `enhanced-15-half-res` | ambient occlusion and light shafts gather at half resolution | part of `WOW_ENH_AO` and `WOW_ENH_SHAFTS` | nothing: the frame matches iteration 14; GPU time drops |
| `enhanced-16-specular` | the ground's sun highlight on the static world too | `WOW_ENH_SPECULAR=1`, `WOW_ENH_SPECULAR_STRENGTH` (0..1, default 0.35); needs `WOW_ENH_BUMP` | rocks, roofs and trunks facing between the sun and the eye: a soft sheen that follows the relief |
| `enhanced-17-entity-relief` | relief, pack normal maps and the highlight on placed scenery the entity path draws | part of `WOW_ENH_BUMP` and `WOW_ENH_SPECULAR`; the maps need `WOW_ENH_TEXTURE_PACK` | a prop or tree inside its fade band, and animated scenery: the surface no longer turns smooth there |
| `enhanced-18-sandstorm` | sand weather's grains as one streaming storm: shared wind, traveling eddies, gust surges, velocity-stretched grains | `WOW_ENH_SANDSTORM=1`, `WOW_ENH_SANDSTORM_DENSITY` (0..4, default 1) | a sandstorm (Durotar, Tanaris), in motion: streaks sweeping one way, swirling as they pass, surging and lulling in waves; near grains fast and bright, far ones slow and faint |
| `enhanced-19-turbulence` | turbulence riding on the streamed storm: churning eddies, a finer shiver octave, per-grain slip | part of `WOW_ENH_SANDSTORM` | the same sandstorm in motion: eddies rolling over and dying instead of gliding, close grains shivering apart, light grains snapping to a gust past heavy ones |

The `WOW_ENH_*` switches are the fork's own, in `crates/benilla-enhanced`; the others are benilla's.
Frame cost, `WOW_FPS_PROBE=600` on the capture scenario `water-noon` at 3200x1800 (macOS/Metal),
three runs each: the frame holds 60 fps in every state, so only the CPU share separates them.
The machine's load moves every figure by 1-2 ms between sessions, so compare within a session:

| Session | Everything off | Sun shadows, entity path | Sun shadows, fast path |
| --- | --- | --- | --- |
| iteration 6 | 6.8-7.7 ms | 10.0-10.4 ms | - |
| iteration 9 | 8.7-9.0 ms | 11.0-11.6 ms | 9.5-9.6 ms |

With all fourteen iterations at their defaults, from a clean build of `enhanced-14-reflect`: 60 fps
held (p99 frame time 18.2-18.6 ms, as with everything off), CPU 9.1-9.5 ms against 6.7-7.3 ms
off in the same session, 166 draws against 94. The frame is vsync-capped, so this says the GPU
keeps up at 3200x1800 with 4x multisampling on this machine (Apple silicon, built-in display),
not how much headroom is left.

Iterations 1-4 cost nothing measurable (6.7-7.3 ms in the first session). With the static world
on the entity path the draw count went 94 -> 888; on the fast path it is 166. In the second
session the fast path alone, shadows off, was worth 0.5-1 ms. GPU time is not separated out yet.

Besides the live shots, a shader change is checked on the server-less captures (`WOW_CAPTURE`),
which repeat byte for byte: the same scenario with the switches off must diff 0.000 against the
build before the change, so the default frame stays the reference's. Iteration 4: 0.000 off;
MAE 0.50 (`water-noon`) and 0.38 (`felwood-night`) on. Iteration 5: 0.000 off; MAE 3.12 and 7.25
against iteration 4. Iteration 7: 0.000 off; MAE 5.50 and 2.08 against iteration 6, all of it on
the water. One `water-noon` run with the switches off came back with a single pixel off by 9 and
a rerun came back identical, so that capture is not strictly byte-repeatable. Iteration 8:
0.000 off; at the defaults `water-noon` is 0.000 against iteration 7 and `felwood-night` 0.000
against the frame with per-pixel light alone (1832 pixels differ). Iteration 9: 0.000 off; with
shadows on, MAE 0.002 (`water-noon`, 15600 pixels) and 0.000 (`felwood-night`) against the same
build on the entity path (`WOW_STATIC_GX=0`). Iteration 10: 0.000 off and 0.000 with shadows
but no grade; the grade at its defaults moves every pixel, MAE 6.23 and 6.19. Iteration 11: 0.000 off; MAE
0.22 on both scenarios with the whole stack on, all of it in creases and at contact lines.
Iteration 12: 0.000 off; `water-noon` MAE 5.03 against shadows alone, `felwood-night` 0.000, the
day share being 0 at night. Iteration 13: 0.000 off and 0.000 with shadows but no relief; with
it, MAE 0.40 (`water-noon`) and 2.26 (`felwood-night`, whose floor is all roots). Iteration 14:
0.000 off (`water-noon` again with the one stray pixel, the same one at 2257,639); with it, MAE
1.51 (`water-noon`) and 0.03 (`felwood-night`), on the water alone.

## The whole stack, checked at the end

At `enhanced-14-reflect`, built in a clean worktree:

- **Tests**: the whole workspace, 13734 pass, with the `glue_mgr` login tests left out. Of those
  113, the same 28 fail at `enhanced-00-baseline` and at `enhanced-15-half-res` whenever
  `WOW_DATA` names an install, each timing out on a "Disconnected from server" dialog against
  the test's own fake server; with `WOW_DATA` unset all 113 pass. The local server is not the
  cause: they fail the same with it stopped and ports 3724 and 8085 refused. The root cause is
  not found; it predates the fork's first iteration.
- **Indoors**: live frames in Orgrimmar's Cleft of Shadow (`.tele ragefire chasm`) and
  Undercity's Trade Quarter, everything off against everything on. No artifact; an interior
  takes no sun shadow, and what changes is the grade and ambient occlusion, which make a dim
  interior dimmer. Under `target/enhanced/final/`.
- **Headroom, by stress.** A capture run is paced to 60 fps (`WOW_NOVSYNC=1` does not uncap
  it), so GPU cost shows only once the frame misses that pace; `WOW_RENDER_SCALE=1.5` draws
  2.25 times the pixels and gets it there. At `enhanced-14-reflect`, everything on ran about
  26 fps at that scale where everything off held 60, and switch by switch two passes carried it:
  ambient occlusion alone and light shafts alone each took the frame to 22-26 fps. At native
  size the stack sat at the 60 fps limit, and under a loaded machine (load average 37-78) it
  fell to 5-26 fps where the reference frame held 46-60. Iteration 15 answers that, below.
- **Linux**: `cargo check` of `benilla-enhanced`, `benilla-assets` and `benilla-world` at
  `enhanced-15-half-res` finishes clean for `aarch64-unknown-linux-gnu` (Docker, `rust:1` with
  the pinned 1.98.1). A type-check only: nothing was linked or run, and no shader was compiled
  for Vulkan.
- **Windows**: not checked. `cargo check --target x86_64-pc-windows-msvc` stops in `blake3`'s
  build script for want of a Windows C toolchain on this machine.
- **Not checked**: the frame on any backend but Metal; a default tuned by play.

## Half-resolution gathers (iteration 15)

The stress above put the cost in two gather passes: ambient occlusion reads the depth buffer 17
times a pixel, light shafts read the shadow map 16 times. Both now gather into a target half the
scene's size and the composite takes the four nearest results, weighted by depth so nothing
bleeds across an edge. The dither went from a 4x4 to a 2x2 pattern to match the four taps.

- **Frame**: against the full-resolution gathers, MAE 0.05-0.07 for ambient occlusion alone,
  0.07 for shafts alone, 0.05-0.15 with everything on; 0.000 with the switches off.
- **Cost**, machine quiet (load average about 4), everything on: 60 fps at native size with
  CPU 9.1-9.2 ms; at 1.5 render scale 51-56 fps (17.9-19.7 ms a frame) where iteration 14 ran
  about 26 fps. The iteration 14 figure was taken at a load average of 6, so read it as roughly
  twice the frame time, not an exact ratio. Ambient occlusion alone and shafts alone now hold
  60 fps at that scale.
- **Under CPU load**, 16 busy loops on 16 cores, three runs each from clean builds of both
  tags: everything off 55-59 fps, everything on 37-53 fps at iteration 14 and 44-55 fps at
  iteration 15. Better, by about 5 fps on average, and still well under the reference frame; the
  runs scatter widely. This loads the CPU only: the collapse to 5-26 fps happened with another
  job on the GPU as well, and that case is not reproduced.
- **Open**: a per-switch GPU time is still a stress inference, not a timer reading; Metal gives
  bevy's pass timers nothing.

## The static world's highlight (iteration 16)

The asset track's generated normal maps (`docs/ENHANCED_ASSETS.md`, `assets-04-normals`) made a
highlight worth having: the reference gives one to the ground alone (`terrainp_s.bls`'s sheen)
and nothing to a wall, a roof or a trunk. `enh_specular` in `static_gx.wgsl` is that same law,
row-9 colour and exponent `light_spec.w`, on the normal iteration 13 tilts, whether by the
brightness guess or by the pack's map.

- **Where**: the retained static pass, outdoors, on lit batches. Not interiors, not unlit
  batches, not characters. Iteration 17 adds the placed scenery the entity path draws.
- **Gated** by the sun's shadow map and its day share: none in shade, none at night.
- **Gloss** is a stand-in until the pack carries roughness: a brighter texel counts as
  smoother, so dark mortar and furrows stay matt. A roughness map would replace that one line.

Checked: 0.000 with the switch off, and the whole stack without it matches iteration 15 byte
for byte; with it MAE 0.11 on `water-noon`, 0.000 on `felwood-night`; with the texture pack on
`durotar-noon`, 0.60 at strength 1.

Cost, from a clean build of the tag with everything else on: 60 fps at 1.5 render scale with
and without the highlight once the machine settled (load average under 13), CPU 10.6-11.7 ms
against 10.8-11.0 ms. Nothing measurable.

The asset track has since built the pack's compressed loader (`assets-06`) and the roughness
maps that replace the gloss stand-in where the pack has them (`assets-07`); the entity path
follows in iteration 17.

Open:

- **A flat low-poly face lights up as one piece.** Without a normal map a facet has one normal,
  so its highlight is a hard-edged wedge; with the pack's maps it breaks up along the relief.
- **It follows the lighting sun**, like every sun term here.

## Relief on the entity path (iteration 17)

Iterations 13 and 16 and the asset track's maps lived in the retained static pass and the
terrain only. A placement inside its fade band leaves that pass for ordinary entities, and so
does every batch the pass declines (animated doodads, mostly), and there the surface turned
smooth and lost its highlight. This iteration carries the three laws to `wow_model.wgsl`:
`enh_bump`, `enh_map_normal` and `enh_specular`, copies of `static_gx.wgsl`'s.

- **Who gets it**: placed scenery only. The world streamer marks the materials it builds for
  ADT doodads, WMO groups and WMO props (`enhanced_relief::stamp`, `clutter_fade.z` bit 14).
  Units, players, GameObjects and ground clutter go through other builders and stay smooth.
  Additive and multiply cards, env-mapped batches, the depth-prime twin and the sky are
  declined.
- **The map**: where the pack holds one for the batch's texture the material binds it
  (binding 103, the albedo's sampler) and sets bit 15; roughness rides its alpha, as in the
  static pass. A map that fails to load is taken back off the material, which keeps the guess.
- **No new switch**: it is `WOW_ENH_BUMP` and `WOW_ENH_SPECULAR` reaching one more draw path.

Checked on the deterministic captures at 3200x1800, the build before against the build after:

- Every switch off: 0.000 on `durotar-noon`, `water-noon` and `felwood-night`.
- The parity instrument is the same scene drawn by the static pass and by the entity path alone
  (`WOW_STATIC_GX=0 WOW_STATIC_MERGE=0`), full stack. With the pack: MAE 0.350 before, 0.004
  after on `durotar-noon`; 0.432 before, 0.008 after on `water-noon`. Without the pack, on the
  brightness guess: 0.425 to 0.007 and 0.481 to 0.009.
- With the static pass on, the frame moves by 0.015 (`durotar-noon`) and 0.150 (`water-noon`):
  the reeds and other animated scenery that pass never drew.

Cost: 60 fps before and after at 1.5 render scale with the whole stack and the pack on both
scenes. Nothing measurable. The three landmark shots render whole; a live frame's clouds and
idle animations swamp a change this size, so they prove nothing beyond that.

Open:

- **Every model pipeline carries the code** while the switch is on, characters included; a
  material without the mark computes the tilt and drops it. A pipeline key would save that, at
  the price of more pipelines.
- **A two-texture batch** takes the relief from its first texture alone; the static pass
  declines those, so there is no reference for it.

## Sun shadows as built (iteration 5)

A Bevy `DirectionalLight` that only casts (`benilla_world::enhanced_sun`) follows the reference's
lighting sun; four cascades reach 220 yd. Its map feeds the reference's own shadow laws: terrain
loses the sun's diffuse and sheen where the reference had the baked MCSH bit, an M2 takes the
shadowed intensity of its `Model2.bls` lobe (0.5) where it had a shade byte, the FFP lanes lose
N.L. Only terrain and models cast: sky, clouds, far mountains, water and skyboxes are muted.

Live at the three landmarks: the Crossroads tree shades the grass and the wall behind it, the
Razor Hill palisade throws its spikes on the ground, the Orgrimmar tower shades the roof below.
Open daylight changes less than a forest does.

Iteration 6 gave the shadow pass a depth-only vertex stage in `wow_model.wgsl` (compiled under
`PREPASS_PIPELINE`) that skins by the rig palette, so a rigged model casts its animated pose. It
carries no normals yet, which ambient occlusion will need.

Iteration 7 closed two gaps. `liquid.wgsl` reads the map in its two lit arms (ADT water and WMO
exterior water): a shaded pixel loses the sun's diffuse and its sheen and keeps ambient times the
depth swatch, so shaded water turns clearly darker and bluer than lit water. The unit blob shadow
(`benilla_app::blob_shadow`) is withheld for a unit whose `InteriorAnchor` is on the exterior
law, where the map draws its real shadow; indoors, and until the anchor resolves, the blob stays.
A unit standing in a building's shade outdoors therefore has neither.

Iteration 8 made the shade tunable. The shadow sun's colour, which no shader reads as light,
carries three numbers from `enhanced_sun::aim_sun` to the shaders: the strength on ground and
models, the strength on liquid, and the day share. The day share is the reference's sun-flare day
envelope (`0xce9818`); at 0 terrain and models return to the baked MCSH shade, so the night frame
is the reference's. The strengths default to 1; the frames named "soft" use 0.6 and water 0.5.

Iteration 9 put the retained static pass (`static_gx`) back to work under shadows. It draws
outside bevy_pbr with bind groups of its own, so `static_gx/render/sun.rs` gives it both halves:

- **Receiving**: bevy's light uniform, cascade array and comparison sampler bound as a third
  group; `static_gx.wgsl` copies bevy_pbr's cascade pick, biases and Castano filter, since that
  module is tied to bevy's own view layout and cannot be imported.
- **Casting**: a render node after bevy's shadow pass draws every assembled region into each
  cascade, depth only, alpha-tested for cutouts. Regions within 320 yd of the eye are assembled
  whether the camera sees them or not, because a tree behind the camera still shades what is in
  front of it.
- **A bevy 0.18 trap**: its shadow specialization unwraps a tick that an entity spawned after the
  lights' visibility check does not have yet. The static pass spawns its fade-band placements in
  that window, so its systems now run after `CheckLightVisibility`.

Open, each a later iteration:

- **The doodad merge stays off** while shadows are on: a merged blob casts its cutout cards as
  solid quads. It is the fallback for batches the retained pass declines, and cost nothing
  measurable in the session above.
- **Shaded water is strong**: the reference's water law has no softer shadow term to borrow, so
  the step from lit to shaded water is the full sun term. A strength factor is the knob.
- **Magma, slime and WMO interior pools** are unlit in the reference and take no shadow.
- **The strength defaults are untuned**: 1.0 until judged in play.

## The colour grade as built (iteration 10)

The FFXGlow combine (`ffx_glow.wgsl`, `combine_out`) is the last step every 3D view passes, on
gamma bytes. The grade sits at its exit: each channel moves `contrast` of the way onto a
smoothstep S-curve, then the colour moves `saturation` times its distance from its own grey. The
amounts reach the shader as defs in thousandths, so the combine's uniform keeps its reference
shape. It grades the glue screens' 3D scenes too, since they share the combine; the UI is drawn
after it and is not graded. The defaults are a first guess, untuned.

## Ambient occlusion as built (iteration 11)

Bevy's SSAO was not usable: it requires a depth and normal prepass, refuses any `Msaa` but `Off`,
and only bevy's lighting reads its result. `benilla_world::enhanced_ao` is a pass of our own that
needs neither prepass nor a change to the lit shaders:

- **Where**: after the opaque pass, before the blended one, on the world camera only. Water,
  particles and glows are drawn afterwards and are not darkened.
- **Gather** (`enh_ao.wgsl`): the scene's own depth buffer, sample 0 when multisampled, to one
  occlusion factor per pixel by the Scalable Ambient Obscurance estimator; normals are rebuilt
  from depth. Radius 1.1 yd, faded out between 45 and 75 yd.
- **Composite**: a depth-aware 4x4 blur of the factor, multiplied into the scene's colour
  attachment, multisampled when the scene is.

Open:

- **It darkens all light, not the ambient share alone.** A crease in full sun darkens as much as
  one in shade. Applying it to ambient only means reading the factor in the three lit shaders.
- **Cutout cards occlude each other**: grass tufts and leaf cards get dark seams where blades
  cross. It reads as depth on grass; on a thin canopy it can read as dirt.
- **Near the camera the radius is capped** at 12% of the frame height, so very close surfaces
  get a narrower band than their distance asks for.
- **No GPU timing**: the pass is two full-screen draws, the gather with 17 depth reads per pixel.

## Light shafts as built (iteration 12)

Bevy's volumetric fog was not used: it lights a fog volume by bevy's own light and would lay a
second fog over the reference's. `benilla_world::enhanced_shafts` is a pass of our own:

- **Where**: after the blended pass, on the world camera only, so the air in front of water is
  lit too.
- **Gather** (`enh_shafts.wgsl`): each pixel's view ray is marched in 16 steps from the eye to the
  scene's depth, at most 140 yd, and each step asks the sun's shadow map whether the sun reaches
  it. The lit share is weighted by a forward-scattering phase function, so the effect lives
  towards the sun.
- **Composite**: a depth-aware 4x4 blur, added in the sun's colour (`light_diffuse`) times the
  day share, so there are none at night.

Open:

- **It is haze as much as shafts.** Lit air brightens everywhere towards the sun; distinct beams
  show only where shade cuts that air, under trees and beside buildings. In open country it is a
  warm veil.
- **It follows the lighting sun**, which the reference keeps between 20 and 37 degrees up all
  day, not the visible sun disc; near dawn and dusk the two disagree.
- **Dense forest zones show little**: under a closed canopy no air is lit (checked at Camp
  Mojache and Splintertree Post).
- **No GPU timing**: 16 shadow-map reads per pixel at full resolution; half resolution is the
  obvious saving.

## Relief as built (iteration 13)

The stand-in for normal maps that needs no new textures. `enh_bump` (in `terrain.wgsl` and
`static_gx.wgsl`) reads a texel's brightness as a height and tilts the lit normal down its slope,
from screen-space derivatives of the height and the position (Mikkelsen's unparametrized bump
mapping), so the 1.12 meshes need no tangents. It feeds the per-pixel light of iteration 4, so
the sun, point lights, the terrain sheen and the shadow bias all read the tilted normal.

- **Where**: the ground and the static world on its fast path. Characters, creatures and
  anything on the entity path (`wow_model.wgsl`) stay smooth: painted skin and cloth emboss
  badly, and a placement in its fade band is too far away for relief to show.
- **What it cannot do**: brightness is not height. A dark stain reads as a pit and a painted
  highlight as a ridge. It works where the painter shaded relief (roots, cobbles, bark, brick)
  and misleads where the texture carries a pattern (a banner, a rug).
- **No roughness**: it changes where light falls, not how shiny a surface is.

Generated normal maps (below) would replace the height guess with real data; the lighting side
they need is this iteration's.

## Water reflections as built (iteration 14)

Screen-space, not planar. A mirrored second render of the world stays out of reach while
benilla's own passes (the retained static pass and its visibility walk, the effect stream, the
sky) serve exactly one `WorldCamera`, so the water reflects what that camera already drew:

- **The copy** (`benilla_world::enhanced_reflect`, `enh_scene_copy.wgsl`): after the opaque pass
  and ambient occlusion, the scene's colour and eye depth go into a 1280x720 image.
- **The march** (`liquid.wgsl`, `enh_reflect`): the liquid material binds that image. Each lit
  water pixel reflects its view ray about the surface normal, tilted by the animated sheet's
  ripple, and steps along it across the copy until the ray passes behind what the copy holds
  there. A ray that never does shows what lies far along it: sky or distant ground.
- **The blend**: Schlick's Fresnel for water, so it is a mirror at a flat angle and nearly clear
  looking straight down, faded out towards the screen's edge.

Open, all of them the method's own limits:

- **Only what is on screen can be mirrored.** A tree above the top of the frame has no
  reflection, and one fades as it nears the edge. Turning the camera changes what the water
  shows.
- **Nothing blended is mirrored**: other water, particles, glows, and light shafts are drawn
  after the copy.
- **The march is coarse**: 28 growing steps with no refinement, so tall reflections can show
  vertical stepping.
- **Magma, slime and interior pools** are unlit in the reference and reflect nothing.
- The liquid material's bind group gained a texture and a sampler for every run; with the
  enhancement off they hold bevy's fallback texture and the shader never reads them.

## The sand storm as built (iteration 18)

The reference spawns each sand grain alone (`spawn_grain`, `0x6793f0`): no grain shares wind with
another, so the faithful pool reads as drifting specks, not a storm. `weather::precip::storm`,
behind `WOW_ENH_SANDSTORM`, replaces the grain pool — and only the pool: the sand mist, its
grainy texture and its own laws are untouched, and with the switch on the reference grains do not
also draw. The motion model is the judged mockup's, in world space:

- **One wind** on the mist's own heading frame (the −1.57 azimuth the murk already streams
  along), 22 yd/s planar with a 2 yd/s sink, eased toward the live heading over ~2 s so a facing
  snap cannot slew the whole field in one frame.
- **Traveling eddies**: the 2-D curl of a two-octave value-noise scalar (wavelength 14 yd),
  sampled in a frame the wind advects, so the eddies ride downwind instead of boiling in place;
  the curl is divergence-free, so grains swirl without bunching into clumps. A separate noise
  channel bobs them vertically.
- **A gust wave**: two octaves of 1-D noise over a 5 s period multiply the wind speed (±35 %)
  and every grain's visibility (down to a 0.55 floor), so the veil surges in waves.
- **The grains**: 3000 at full grade, scaled by the weather ramp and by
  `WOW_ENH_SANDSTORM_DENSITY` (0..4); recycled through a wrapping camera-local box (±40 yd,
  eye−10 to eye+14) with a 0.3 s re-fade so the wrap never pops; stretched along their velocity
  (0.045 s of motion per half-quad, longer near the eye), 2.2 era px wide; tinted by the zone's
  storm fog colour exactly as the reference grains are, fading out by 40 yd, so distance gives
  parallax layers. Grains die against ground and roofs through the weather height grid — the
  sim-side stand-in for a depth fade.

The storm keeps an RNG of its own, so rain and snow spawn identically either way; the murk's
puffs still land differently with the switch on, because the skipped grain spawns no longer
draw from the shared stream. The laws are untouched — only the particular draw moves.

Cost, `WOW_FPS_PROBE=600` on `durotar-noon` at 3200x1800 with the whole stack on and sand
weather forced at full grade, three runs each: 60.0 fps held both ways; CPU 8.0-8.1 ms with the
storm against 9.1-9.5 ms with the reference pool. The storm is cheaper than the pool it
replaces: at full grade the pool integrates tens of thousands of live grains where the storm
streams 3000. Byte-identity: `durotar-noon` with the switch unset diffs MAE 0.000 (max 0)
against a build of the previous commit, both bare and with sand weather forced.

Open, for a later iteration:

- **No soft-particle fade**: the effect stream's shader has no depth tap, so a streak crossing a
  wall face below its roof line clips hard instead of fading; the height grid only catches what
  is under it from above.
- **No per-grain scene lighting**: the whole field wears the fog colour, like the reference's
  grains; a sun-side brightening would need the storm in a lit lane.
- **A drain truncates the field's tail**: the eased density retires grains over about a second
  of a clear-down, a few per frame, rather than each by its own fade.

## Turbulence as built (iteration 19)

Iteration 18's eddy field was frozen noise advected with the wind: neighbouring grains ride the
same eddy forever, so the whole cloud glides as one body — a stream taken too literally, as
judged from the clips. Three ingredients put the churn in, all inside `weather::precip::storm`
and the existing switch; the strength is baked into the constants, no new switch or knob, and
the turbulence rides on the 22 yd/s sweep rather than replacing it:

- **Temporal churn**: each curl octave crossfades toward an independent sibling field under a
  per-octave rotor (`cos·a + sin·b`), so an eddy rolls over and dies within a quarter turn
  instead of gliding forever. The rotor preserves the field's energy, every octave stays a pure
  curl (so still divergence-free), and smaller eddies turn over faster (0.25/0.5/1.1 rad/s). A
  scrolled offset was rejected: it only glides the same eddies sideways.
- **A finer octave**: a third curl layer at 3.5 yd wavelength and 2.0 yd/s, rougher per yard
  than both coarse octaves, so close grains shiver against each other instead of riding one
  eddy in lockstep.
- **Per-grain slip**: each grain carries an inertial lag of 0.05–0.45 s — its heft, so heavy
  grains trail a gust while light ones snap to it and overtake — plus a mean-reverting flutter
  walk (1.9 yd/s, 0.7 s correlation, vertical share halved) on an RNG forked at spawn, so the
  shared spawn stream's draws stay in lockstep whatever each grain's walk consumes.

Cost, `WOW_FPS_PROBE=600` on `durotar-noon` at 3200x1800, stack on, sand forced at full grade,
three runs each in one session: 60.0 fps held both ways; CPU 8.4-9.8 ms with the churned storm
against 9.3-9.8 ms with the reference pool, so still at or under the pool it replaces.
Byte-identity: switch unset, `durotar-noon` bare and sand-forced, MAE 0.000 (max 0) against a
build of the previous commit. The iteration-18 open items (soft-particle fade, per-grain scene
lighting, per-grain fade on clear-down) stand unchanged.

## Roadmap to unblock

Everything on the original list is built in some form. Two of them are stand-ins for the full
version: relief from brightness (13) for generated normal maps, and screen-space reflections (14)
for a mirrored render.

### Normal maps and PBR materials

The 1.12 textures are colour only, so this waits on generated maps.

1. An offline tool: extract, upscale, generate a normal and a roughness map per texture, into a
   pack folder outside the install and outside git.
2. A texture override: a pack file loads in place of the install's.
3. The map sampled in place of iteration 13's brightness slope; the tangent-free derivation
   there carries over.
4. A roughness-driven specular term on the per-pixel lighting of iteration 4.

Steps 1 and 2 alone give sharper textures up close with no lighting change.

Expected: strong on brick, stone, bark and plate under a moving light; risky on hand-painted
textures with painted shading, which can end up lit twice. Only as good as the generated maps.

### Planar water reflections

The full version of iteration 14: the scene rendered a second time, mirrored at the water height.

1. A second world camera mirrored at the water plane, with a clip plane at the surface.
2. Every pass of benilla's own taught a second view: `static_gx` and its visibility walk, the
   effect stream and the sky all serve exactly one `WorldCamera` today. This is the blocker, the
   work of iteration 9 once per pass.
3. `liquid.wgsl` reading that texture where the screen-space march misses.

Expected: reflections of what is off screen, at roughly twice the scene's draw cost while water
is in view.
