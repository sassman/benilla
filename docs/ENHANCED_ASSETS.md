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

### assets-02-terrain-res

Engine side, closing the pilot's three smaller opens in one iteration: terrain layer
arrays build at 1024 when the pack is on (`layer_tex_size()`; the reference 256 stays the
unset value, pinned by a test), the pack logs its first serve and each file at debug, and
a `durotar-noon` capture scenario frames Razor Hill tileset ground for the byte-exact flow.

**Results.** Razor Hill's ground recovers the painted detail the pilot lost: the dune's
diagonal brush streaks and the marbled colour are back, judged in a three-way crop against
the pilot's flat orange. What stays lost is the fine gravel speckle — that is the upscaler
denoising, a pipeline question now, not a resolution clamp. `durotar-noon` off against on
moves hard (whole-frame MAE 6.687, a third of all pixels), the off frame is byte-identical
to the pre-change build, and the landmark MAEs sit at 0.0153/0.0218/0.0176. No seams, no
tile-boundary mismatch in the static frames; a pan capture would settle flicker proper.

**Cost.** Decoded 1024 RGBA8 layer slots take ~25x the layer-array memory of the packed
256 blocks (~251 MiB against ~10 MiB on the Durotar scene). Encoding the pack as
KTX2/BC instead of PNG is the opened fix. Perf stayed clean; the pack-on runs hitched
less than off.

### assets-03-wmo

Pipeline side, no engine change: the buildings join the pack. Scoped by reading the
texture lists out of the WMO files themselves — Orgrimmar is one WMO, and the building
surfaces live under `Dungeons\Textures\` — the bake gains the WMO families of the three
landmarks. Wrap padding now also covers the tiling wall families, a guard stops the
colour bleed from smearing WMO walls (their alpha is a blend weight over real colour, not
transparency), and the whole bake is one command, `scripts/enhance-textures/bake.sh`.
Generated normal maps for every pack texture are staged alongside for the next iteration.

**Results.** Buildings change at all three landmarks: Orgrimmar's roof shingles, rope
wraps and log grain; Razor Hill's tusk canvas stitching and birch bark rings; the
Crossroads tower. One regression found: the Crossroads stone wall loses its crisp block
definition to over-smoothing, the same denoising family as the gravel speckle. Opened:
per-family model choice in the bake — a sharper, detail-preserving model for stone and
gravel, the pipeline's documented iterate point.

### assets-04-normals

The roadmap's third step closes: where the pack holds `<texture>_n.png`, `WOW_ENH_BUMP`
lights from the real tangent-space map in place of the brightness guess, on the same
derivative-based tangent-free path, in terrain and the static pass alike. One knob —
`ENH_BUMP_STRENGTH` scales both sources — and no new switch: map plus bump means the real
thing, anything else keeps the guess. Characters stay smooth on purpose. The maps come
from `scripts/enhance-textures/normals.py` (PBRify, one per pack texture, unit-length,
neutral under cutouts); a map that fails to load falls back to the guess rather than
wedging the region.

**Results.** Relief follows real surface structure now. The thatch roofs shade per straw
bundle, the trunk pillars show directional bark furrows with crisp rope wraps, the
palisade logs gain grain and knots — and the guess's false relief is gone: cracked clay
reads as etched crack lines over evenly lit plates instead of mottled stains (guess
against map on the `durotar-noon` capture: MAE 0.390). No inverted relief against the
13:00 sun, no shimmering, no seams where a mapped layer meets an unmapped one. With
either switch down the frame stays byte-identical, also under sun shadows.

**Cost and open.** The terrain normal array doubles the decoded layer-array memory when
on; the KTX2/BC pack encoding opened by assets-02 covers both. A moving-light pass would
settle the green-channel handedness beyond the still frame's evidence. The roughness map
and its shininess term remain the roadmap's last step.

### assets-05-stone-model

Pipeline side, no engine change: the bake chooses its upscale model per family. A
`SHARP_FAMILIES` pattern list in `bake.sh` routes the stone and gravel families through
4x_NMKD-Siax_200k (WTFPL) while everything else stays on Remacri — Siax keeps the chisel
grain and speckle that Remacri's denoising eats, at the cost of a faint invented weave on
large smooth surfaces, which is why plaster, sand and wood keep the default. 48 textures
re-baked, each with a regenerated normal map: the Durotar and Barrens rock, road and
gravel tiles, the dungeon rock set, the boulder bases, the Crossroads inn's stone masonry
(found by diff heatmap after the first A/B left the walls unchanged), and the orc stone
floors and trims. Rejected on license: UltraSharp (NC), NickelbackFS (GPL); rejected on
quality: Nomos8kSC, which repaints crack lines with invented edges and blotches the
speckle.

**Results.** The block cracks, pock marks and gravel speckle return at texture level with
no halos — the over-smoothing regression opened by assets-02 and assets-03 closes. In
game the change is subtle at landmark distance but sits exactly on the re-baked surfaces:
against same-pack run noise, the Crossroads wall moves MAE 0.0033 (noise 0.00002), its
road 0.0080 (0.0001), Razor Hill's ground 0.0035-0.0043 (0.0006). No seams, no shimmer,
no colour drift.

**Opened.** `bake.sh` still stops short of the normal-map step, so a full rebake leaves
`_n.png` stale; the new `--only` flag on `normals.py` makes wiring it in cheap.

### assets-06-ktx2

Both sides of the handshake: the bake encodes every pack texture, diffuse and `_n` alike,
to BC7 KTX2 with a full mip chain and zstd beside the PNG (`ctt`, MIT/Apache/Zlib), and
the engine serves `<stem>.ktx2` ahead of `<stem>.png` on every pack probe, uploading the
blocks through the reference's own BC passthrough. Terrain layer size became per tile on
the way: 1024 only where a layer actually comes from the pack, the reference 256 DXT
passthrough otherwise, so non-pack zones stop paying for the pack entirely. A tile mixing
pack and vanilla layers takes the decoded path, logged per tile; the bake gained the
shared tilesets the pilot zones' ADTs reference, which turns mixing into a border case.
Matte tilesets bake their alpha stomp in, since BC7 blocks take no per-texel write at
runtime.

**Results.** On the Durotar scene the layer arrays cost ~63 MiB as BC7 against ~251 MiB
decoded from PNG and ~10 MiB with the pack off — the 4x cut — and pack-on loading now
settles in pack-off time, the PNG decode and CPU mip pass being gone. Quality holds: BC7
against PNG moves `durotar-noon` by MAE 0.336 with no banding on the painted sand
gradients, and BC7 normal maps light the cracked clay indistinguishably. With every
switch unset both captures stay byte-identical to the pre-change build. A forced mixed
tile matched the all-BC7 frame exactly: BC7's decode is fully specified, so the CPU
fallback and the GPU agree.

**Found by this iteration.** ctt's default straight-alpha pipeline destroys RGB wherever
alpha is low — and WMO walls carry blend weights there, so whole walls rendered black
until the bake pinned `--input-alpha opaque`. And its sRGB default filters mips in linear
light where the engine's policy is gamma bytes, so the bake pins linear in and out.

**Opened.** BC5 normal maps would halve the normal array again but need an availability
signal that does not ride in alpha; the pack-src manifest is stale for the newly baked
shared tilesets until a full bake rerun.

### assets-07-roughness

The roadmap's last step: generated roughness feeds the shininess term. Roughness rides in
the material map — the `_n` alpha channel, which the static pass never used (its
availability is a record bit) — so the gloss costs no new binding and the engine change
is shader-only: where the alpha holds a real value, `WOW_ENH_SPECULAR` shades from
measured roughness in place of its brightness guess; alpha 255 is the sentinel for "no
roughness baked" and keeps the guess, so a pack baked before this iteration behaves
exactly as enhanced-16 shipped. Real values clamp below the sentinel so BC7 endpoint
wobble cannot cross it. Tileset maps are excluded on purpose: the terrain shader reads
that alpha as its map-vs-guess blend, so terrain keeps the guess until an availability
signal lives outside alpha. The maps come from `scripts/enhance-textures/roughness.py`
(PBRify RoughnessV2, composited into the sibling `_n.png`), and `bake.sh` now runs the
normals and roughness steps itself before encoding, closing assets-05's stale-maps open.

**Results.** The model reads this art the right way up: thatch flat mid-rough, stone
varying with block structure (cracks roughest, worn faces smoothest), painted metal
smoothest along its highlight edges. In the specular A/B the hut canvas loses the uniform
guess-sheen and varies per plate, the roof sheen follows the shingle rows, and terrain
plus every un-packed static stay pixel-identical — the assets-04 fallback pattern again
(whole-frame MAE 0.0055, all differing pixels on pack-covered statics). With every switch
unset, and with specular on but no pack, the frame is byte-identical to the pre-change
build.

**Opened.** Terrain roughness and BC5 normals share one prerequisite: an availability
signal that does not ride the `_n` alpha. The uniform ~20 s `glue_mgr` login-test
timeouts correlate with a server already holding the login port; still unexplained at
HEAD either way.

### assets-08-terrain-roughness

The track's last engine-side open closes. A terrain layer's "has a real normal map"
signal moves off the `_n` alpha onto a flag bit in the per-vertex layer word
(`LAYER_HAS_MAP`, bit 16 above the array index; seven flag bits stay free), and the freed
alpha carries measured roughness for tilesets exactly as it does for the statics — same
sentinel, same clamp. `roughness.py` now covers tilesets (wrap padding, since they repeat
across the terrain; measured values kept under a zero alpha, which there means a sheen
mask, not a cutout), and the terrain gloss shades from the map where the bit is set, the
brightness guess otherwise, selected per layer and blended with the splat weights so a
mapped and an unmapped layer cannot seam.

**Results.** With every switch unset both captures stay byte-identical. The availability
refactor alone moves the bump-only frame by a normalised MAE of 1e-6: the old path's
availability was the BC7-decoded alpha, which wobbles a hair under 1, where the bit is
exact, so mapped terrain now takes the full map weight. The gloss A/B on the same build
(guess against measured) lands at MAE 0.0005 with the heat exactly on the ground: the
guess's sheen carried the diffuse texture's own brightness as sparkle across the sunlit
clay, where the measured map reads desert dirt as rough and lets the sun wedge sit
matte — calmer, and physically the right answer. No seams on the splat boundaries,
judged on the amplified diff.

**Settled.** BC5 normal maps are retired, not deferred: with roughness riding the `_n`
alpha, BC7 carries normal plus roughness at one byte per texel in one array, while BC5
would need a separate roughness channel at half a byte more plus a binding. The
availability signal this iteration built was the last reason to wait.

### assets-09-world-bake

The pilot becomes the pack: the bake goes world-wide. The scope config collapses from
hand-picked zones to the whole surface classes — every tileset in the chain, and every
root WMO's referenced textures, derived from the chain listing itself (a group file is
`<root>_NNN.wmo`; its textures live in the root) instead of a hand-coded landmark list,
with the glue screens' Interface references excluded with the rest of the UI. The sharp
list extends by family name, never by zone, since a zone name would miss the same surface
elsewhere: the tilesets gain rubble, shale, cobble and brick (bare "Stone" would catch
the Stonetalon zone prefix, so its non-cobble tiles are named as families), the WMO side
gains the brick directory wholesale and a stone-family name pattern across every subdir.
The encode loop goes one-job-per-core — each file's encode is independent and ctt takes
one file at a time — with per-job logs and a fail-fast abort, verified byte-identical to
the serial loop's output on a probe set before the swap.

**Results.** 3,663 textures — ~14.7x the pilot — split 747 Siax / 2,916 Remacri, still a
disjoint partition by construction; the pack lands at 19 GB (diffuse + material maps +
7,326 KTX2) against the 25 GB stop line. The full bake runs ~1.9 h wall on MPS, the
parallel encode doing 7,328 files in 434 s where the serial loop projected ~2 h. Zero
decode failures, zero WMO-root read failures; the src manifest now carries every entry,
closing the stale-manifest open, and a re-upscaled pilot texture reproduced its KTX2
byte-identically. With every switch unset both captures stay byte-identical. New-zone
spot checks: `stormwind` moves by MAE 2.1 and `felwood-noon` by 13.4 pack-on, with no
missing-texture holes, seams, wrong colours or cutout halos in the crops. Handedness
holds under a moved light: cobble relief lights on the same side at noon and under the
55° midnight moon (the engine pins sun azimuth, so elevation is what a clock move can
exercise). Cutout alpha is clean: binary sources keep their exact zeros through the
chain; the "never reaches zero" cases are 4-bit-alpha sources whose low tail is authored
edge gradient, not a threshold bug — documented, not fixed. One stray pruned: a pilot-era
orc-name over-selection no WMO references.

**Opened.** Felwood's root-mat tilesets visibly soften under Remacri — the gravel
finding's denoising family again — making them candidates for the sharp list; a
maintainer call, since the family line between "painted roots" and "ground detail" is
taste.

### assets-10-reshade

The assets-09 open closes, and not the way it was opened: the Felwood root mats were
candidates for the sharp list, but a Siax trial amplifies the source's DXT compression
blocks into false hard edges on these organic tiles — the model swap is ruled out, not
deferred. What the mats actually lose under Remacri is not resolution but shading: the
upscaler lifts the deep shadow pockets between the roots, and at viewing distance those
pockets are the structure. The fix is a luminance transfer, `reshade.py`: multiply the
upscaled texture by the ratio of the source's blurred luminance to the upscale's (sigma
6, gain clamped to [0.25, 4] so near-black quotients cannot blow out), which keeps the
upscaler's clean texels and moves only the low-frequency brightness field back to the
source's. The step is per-family and opt-in — `RESHADE_FAMILIES` beside the sharp list,
same pattern grammar, independent of the model split — and runs after the upscale but
before the maps, so the restored shading also feeds the generated normals and roughness.
The blur is a separable float Gaussian (torch, already a pipeline dependency): an 8-bit
blur would quantize the gain exactly where it matters, in the near-black pockets.

**Results.** The list ships with one pattern, the Felwood root family, six tiles
(`_s` and Alpha variants included — they are diffuse-like and take the same path).
Alpha stays byte-identical through the step on all six. The float blur agrees with the
ImageMagick prototype that was judged good at MAE 0.3. Texel-level, the reshade moves
the pack PNGs by MAE 1.8–2.4; in game, `felwood-noon` moves by MAE 3.4 against the
pre-reshade pack with the heat on the root mat, and a same-pack repeat capture is
bit-identical, so the whole delta is the pack change. The crops show the shadow web
between the roots back where the pre-reshade mat reads flat. No crate code changes;
with every switch unset nothing reads the pack.

**Opened.** Other painted-shading families likely flatten the same way — the mechanism
now exists and takes one pattern per family, but each addition is judged on its own
crops, not swept in.
