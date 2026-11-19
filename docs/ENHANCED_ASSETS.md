# ENHANCED_ASSETS — AI-reworked assets

The second half of the fork experiment, companion to `docs/ENHANCED.md`. The engine side
renders 1.12.1 better; this side feeds it better assets, reworked with AI tooling from the
player's own install. Fork-only, like everything else on `enhanced-visuals-experiment`.

## Rules

- **The pack is baked locally, from the player's own MPQs.** No Blizzard bytes enter git,
  ever. What ships is the pipeline: our scripts and redistributable model weights (CC0 or
  BSD), never the output.
- **The pack lives outside the install and outside git**: `benilla-config/texture-pack/` by
  default. The install stays read-only, as always.
- **Off by default.** Without `WOW_ENH_TEXTURE_PACK` set, every frame is the reference's,
  byte for byte. The switch follows the `benilla-enhanced` env-var pattern, not a CVar.
- **Textures first.** Meshes have no practical AI path, audio is a maybe for later; textures
  have mature tooling and the biggest payoff.

## The pipeline

`extract → preprocess → upscale → maps → postprocess → encode → pack`

1. **Extract.** `benilla-extract` walks the real patch chain, so the bake sees exactly what
   the client resolves. Each texture decodes to PNG with a sidecar manifest: source
   encoding, alpha depth, original size — needed again at encode time.
2. **Preprocess.** Split alpha from RGB. Bleed colour into transparent texels, or upscaled
   edges grow dark halos. Wrap-pad tileable textures (tilesets, walls), mirror-pad the rest,
   or every seam shows after upscaling.
3. **Upscale.** ESRGAN-family models via `spandrel`, one long-lived process for the whole
   batch. World art: 4x_foolhardy_Remacri or NMKD-Superscale. Diffusion upscalers are
   rejected: they invent detail and destroy the hand-painted style. UI and icons stay
   untouched — AI blurs deliberate pixel edges.
4. **Maps.** PBRify generates a normal map per texture; roughness waits until the engine has
   a shininess term to feed.
5. **Postprocess.** Crop the padding, recombine alpha, regenerate nothing by hand: mips come
   from the encoder. Matching low-frequency colour back to the source kills upscaled DXT
   blocking.
6. **Encode.** PNG while the pilot runs; KTX2 with a regenerated mip chain once the loader
   prefers it.
7. **Pack layout** mirrors archive paths: `Tileset/Durotar/<name>.png`.

## The override

`WOW_ENH_TEXTURE_PACK=<dir>`: a texture present in the pack loads in place of the
install's. Both read routes honour it — the Bevy asset source and the direct chain reads —
or part of the world silently stays vanilla.

## Handshake with the engine side

From the `ENHANCED.md` roadmap, "Real normal maps and materials":

- Generated normal maps replace the brightness guess of the bump iteration, on the same
  tangent-free path. The lighting they need already exists.
- The roughness map feeds the shininess term, once built.
- Terrain layers are packed into fixed 256² arrays today, so upscaled tilesets are minified
  back until that is lifted. Buildings, props and doodads get the full benefit now.

## Iterations

The asset track runs under the same discipline as the engine track in `docs/ENHANCED.md`:
one change per iteration, stacked on the last, tagged `assets-NN-<name>` (plain `git tag`,
local only — never the pushing alias), and written up below with what changed, how it was
judged, and the shots. Judgement is always pack on against pack off on the same build, via
`scripts/enhanced-shots.sh`.

### assets-01-upscale (pilot)

Scope: the Durotar and Barrens tilesets plus Orgrimmar prop textures, upscaled 4x with
Remacri, diffuse only. Razor Hill's huts turned out to use unnamed shared orc WMO
textures, so the building half of the pilot is Orgrimmar's doodads. The engine prefers
`_s` tileset variants, so the pack carries `Foo_s.png` wherever the chain resolves
`Foo_s.blp`.

**Bake.** The whole pilot set baked on the GPU (MPS matched CPU within 1/255). At the
texture level the DXT blocking is gone and the painted style holds: the throne-room wood
resolves its wolf emblem and grain, the dirt sharpens without invented detail.

**In game**, pack on against pack off, same build, 3200×1800, preflight clean:

- The Crossroads: the clear win. The dark DXT mottling on the Barrens ground is gone,
  the surface reads cleaner at every distance. MAE 0.0210.
- Razor Hill: mixed. Durotar cliffs smooth subtly; mid-distance dirt turns visibly
  flatter — the fixed 256² layer array minifies the upscale straight back and the
  vanilla grain loses out. MAE 0.0109.
- Orgrimmar: near unchanged (MAE 0.0087). The camera sees WMO building textures, which
  the pilot does not cover.
- No seams, no wrong colours, no missing textures. The failure mode is detail loss on
  minified tilesets, not over-sharpening.

MAE is off-vs-on on live frames, so moving characters and flames contribute; the diff
heat sits on the pack's surfaces.

**Off-default proof.** The `water-noon` capture with the switch unset is byte-identical
to the same build's plain capture (0.000). With the pack set it is also 0.000, which is
correct: no capture scenario plays over pilot terrain, so the run doubles as a
no-leakage check.

**Opened by this iteration:**

- The 256² terrain layer array is the binding limit for tilesets; lifting it is the
  prerequisite for terrain to profit at all.
- WMO textures join the pack next, so cities and Razor Hill's huts read enhanced.
- The pack loader logs nothing; a load-count line would make run proofs cheaper.
- A Durotar or Barrens capture scenario, so the byte-exact flow can also show the pack on.
