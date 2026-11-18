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

The `WOW_ENH_*` switches are the fork's own, in `crates/benilla-enhanced`; the others are benilla's.
Frame cost is not measured for any of them yet (`WOW_GPU_MS=1` is the instrument).

## Next, ready to build

- **Per-pixel lighting**: the light sum of `terrain.wgsl` and `wow_model.wgsl` moves from the
  vertex to the fragment stage.
- **Colour grading**: a curve in the FFXGlow combine.

## Roadmap to unblock

Two pieces of groundwork unlock most of it: per-pixel lighting (sun shadows, normal maps) and a
depth and shadow pass that runs benilla's vertex stages (sun shadows, ambient occlusion).

### Sun shadows

benilla lights with the reference's own maths and has no Bevy light in the scene.

1. Per-pixel lighting, so a shadow darkens the sun's share only.
2. A Bevy `DirectionalLight` that follows benilla's sun direction and renders a shadow map.
3. A shadow pass that runs benilla's skinning and alpha test.
4. The shadow map read in the terrain and model shaders; blob and MCSH shadows off while it is on.

Expected: the largest single change; objects stop floating and the hour reads from the ground.

### Ambient occlusion

Bevy's SSAO requires `DepthPrepass` and `NormalPrepass`, refuses any `Msaa` but `Off`, and only
Bevy's lighting reads its result.

1. The depth and normal prepass with benilla's vertex stages (shared with shadows, step 3).
2. The multisampling conflict: an occlusion pass of our own, or a post-process anti-aliasing in
   place of iteration 1.
3. The result applied to the ambient share in our shaders.

Expected: depth in shade, where 1.12 is flattest: interiors, under roofs, between rocks.

### Normal maps and PBR materials

The 1.12 textures are colour only, so this waits on generated maps.

1. An offline tool: extract, upscale, generate a normal and a roughness map per texture, into a
   pack folder outside the install and outside git.
2. A texture override: a pack file loads in place of the install's.
3. Tangents, which the 1.12 meshes lack: derived in the shader first, computed at load if needed.
4. Per-pixel lighting with a roughness-driven specular term.

Steps 1 and 2 alone give sharper textures up close with no lighting change.

Expected: strong on brick, stone, bark and plate under a moving light; risky on hand-painted
textures with painted shading, which can end up lit twice. Only as good as the generated maps.

### Light shafts

Bevy's volumetric fog needs a shadow-mapped light, so it follows sun shadows; benilla's own
distance fog has to be reconciled with it.

### Water reflections

Bevy's SSR needs deferred rendering, which benilla does not use. The route is a pass of our own:
the scene mirrored at the water height into a texture, blended in `liquid.wgsl`.
