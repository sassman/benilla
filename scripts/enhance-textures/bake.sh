#!/usr/bin/env bash
# bake.sh - the whole texture-pack bake as one command, per
# docs/ENHANCED_ASSETS.md "The pipeline": extract list -> decode -> upscale
# -> encode -> pack. Reruns are full rebakes: the pack is derived state, never
# edited.
set -euo pipefail

# --- config -----------------------------------------------------------------
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
DATA="${WOW_DATA:-$REPO/WoW/Data}"                 # the player's install, read-only
SRC="$REPO/benilla-config/texture-pack-src"       # decoded PNGs + manifest.json
PACK="$REPO/benilla-config/texture-pack"          # what WOW_ENH_TEXTURE_PACK points at
MODEL="$REPO/benilla-config/texture-pack-models/4x_foolhardy_Remacri.pth"
# Remacri denoises fine grain away with the noise (the gravel speckle, the
# stone-block definition), so the families that live off that grain upscale
# through Siax (WTFPL), which keeps it, at the price of a faint invented
# weave on large smooth areas - acceptable on stone, not on painted plaster.
SHARP_MODEL="$REPO/benilla-config/texture-pack-models/4x_NMKD-Siax_200k.pth"

# The stone and gravel families, as case-insensitive grep -E patterns over
# pack-relative /-separated paths, named by family across every zone: a zone
# name would miss the same surface elsewhere. Wood, sand, fur and plaster
# siblings in the same directories stay on the default model.
SHARP_FAMILIES=(
  # rock, cobble, rubble, shale, brick and cracked-clay tiles; bare "Stone"
  # would catch the Stonetalon zone prefix, so its two non-cobble tiles are
  # named as families instead
  'Tileset/[^/]+/[^/]*(Rock|Road|Gravel|Cracked|Pebble|Rubble|Shale|Cobble|Brick|SandStones|StoneHighlight)'
  'Tileset/Durotar/DurotarDirt(_s)?\.'                    # the gravel-speckle ground; Smooth stays painted
  'Dungeons/Textures/rock/'                               # rock faces, all of them
  'Dungeons/Textures/brick/'                              # brick and block surfaces, all of them
  'Dungeons/Textures/walls/[^/]*WALL_BRKS'                # boulder wall bases
  'Dungeons/Textures/walls/MM_OGRMR_WALL_0[145]\.'        # stone-block walls; 02/03 are plaster and hide
  # the orc set's stone-block floors and trims, named singly: their wood,
  # sand and rug siblings must not catch the weave
  'Dungeons/Textures/FLOOR/MM_OGRMR_(FLOOR_0[13]|GROUND_01|ROAD_01)\.'
  'Dungeons/Textures/TRIM/MM_OGRMR_(TRIM_02|ROAD_TRIM_01)\.'
  # every other WMO subdir, by the stone family's own names
  'Dungeons/Textures/[^/]+/[^/]*(stone|rock|gravel|cobble|boulder|brick)[^/]*\.'
)

# Families whose painted shadow pockets the upscaler lifts (micro-contrast
# loss), restored by reshade.py's luminance transfer after upscaling. Siax is
# no answer here: on these tiles it amplifies the source's DXT blocks into
# false edges. Same pattern grammar as SHARP_FAMILIES; the two lists are
# independent, reshade runs on whichever model's output.
RESHADE_FAMILIES=(
  'Tileset/Felwood/FelwoodRoots'  # the root mats, _s and Alpha variants included
)
# A python with scripts/enhance-textures/requirements.txt installed.
VENV="${BAKE_VENV:-$REPO/scripts/enhance-textures/.venv}"

# What goes in the pack: case-insensitive grep -E patterns over the chain
# listing (archive paths, backslash-separated). One line per scope.
CATEGORIES=(
  '^Tileset\\.*\.blp$'                                     # every zone's terrain, _s variants included
  '^World\\Kalimdor\\Orgrimmar\\PassiveDoodads\\.*\.blp$'  # pilot: Orgrimmar props
)

# Pack paths that tile across building faces, so the upscaler wrap-pads them
# like tilesets. Windows, decoration and devices are cutouts and emblems, not
# repeating surfaces; the per-instance sets (deadmine, razorfen, ...) mix
# cutouts with surfaces. Both keep the default seam-free mirror pad.
WRAP_PREFIXES=(
  'Dungeons/Textures/walls/'
  'Dungeons/Textures/roof/'
  'Dungeons/Textures/floor/'
  'Dungeons/Textures/trim/'
  'Dungeons/Textures/ceiling/'
  'Dungeons/Textures/rock/'
  'Dungeons/Textures/wood/'
  'Dungeons/Textures/metal/'
  'Dungeons/Textures/brick/'
  'Dungeons/Textures/pillar/'
)
# ----------------------------------------------------------------------------

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
start=$SECONDS

cargo build --release -q -p benilla-formats --bin benilla-extract
extract="$REPO/target/release/benilla-extract"

# 1. Extract list: one listing of the whole patch chain, sizes stripped.
"$extract" "$DATA" list | sed -E 's/^ *[0-9]+ +//' > "$work/list.txt"
grep -iE '\.blp$' "$work/list.txt" > "$work/blps.txt"

for pat in "${CATEGORIES[@]}"; do
  grep -iE "$pat" "$work/blps.txt" || true
done > "$work/by-category.txt"

# The WMO texture scope comes from the models themselves (MOTX): every root
# WMO in the chain (a group file is <root>_NNN.wmo; its textures live in the
# root), resolved case-insensitively against the chain listing so the manifest
# carries the archive's spelling. The glue screens' backdrop models reference
# Interface textures, which stay out with the rest of the UI.
grep -iE '\.wmo$' "$work/list.txt" | grep -ivE '_[0-9]{3}\.wmo$' > "$work/wmo-roots.txt"
: > "$work/refs.txt"
while IFS= read -r root; do
  if "$extract" "$DATA" extract "$root" "$work/root.wmo" > /dev/null 2>&1; then
    strings "$work/root.wmo" | grep -iE '\.blp$' >> "$work/refs.txt" || true
  else
    printf 'wmo read failed: %s\n' "$root" >&2
  fi
done < "$work/wmo-roots.txt"
awk 'NR==FNR { want[tolower($0)] = 1; next }
     tolower($0) in want' "$work/refs.txt" "$work/blps.txt" \
  | { grep -ivE '^Interface\\' || true; } > "$work/by-wmo.txt"

sort -uf "$work/by-category.txt" "$work/by-wmo.txt" > "$work/selected.txt"
listed=$(wc -l < "$work/selected.txt" | tr -d ' ')

# 2. Decode each BLP to a PNG mirroring the archive path.
extracted=0 failed=0
while IFS= read -r path; do
  png="$SRC/$(printf '%s' "${path%.[Bb][Ll][Pp]}.png" | tr '\\' '/')"
  mkdir -p "$(dirname "$png")"
  if "$extract" "$DATA" blp "$path" "$png" > /dev/null 2>> "$work/decode-errors.txt"; then
    extracted=$((extracted + 1))
  else
    failed=$((failed + 1))
    printf 'decode failed: %s\n' "$path" >&2
  fi
done < "$work/selected.txt"

# The sidecar manifest: source encoding facts the encode step needs again.
"$VENV/bin/python" -I - "$work/selected.txt" "$SRC" <<'PY'
import json, sys
from pathlib import Path
from PIL import Image

selected, src = Path(sys.argv[1]), Path(sys.argv[2])
files = []
for internal in selected.read_text().splitlines():
    png = internal[: internal.lower().rindex(".blp")].replace("\\", "/") + ".png"
    path = src / png
    if not path.exists():
        continue
    with Image.open(path) as img:
        files.append({"internal_path": internal, "png": png,
                      "width": img.width, "height": img.height})
(src / "manifest.json").write_text(json.dumps(
    {"source": "WoW/Data patch chain", "files": files}, indent=2) + "\n")
PY

# 3. Upscale the whole tree into the pack; the pack mirrors the src layout.
# One pass per model: the sharp families' paths are carved out of the walk
# first, the default model gets the rest.
wrap_args=()
for p in "${WRAP_PREFIXES[@]}"; do wrap_args+=(--wrap-prefix "$p"); done
(cd "$SRC" && find . -name '*.png' | sed 's|^\./||') | sort > "$work/pngs.txt"
for pat in "${SHARP_FAMILIES[@]}"; do
  grep -iE "$pat" "$work/pngs.txt" || true
done | sort -u > "$work/sharp.txt"
grep -vxFf "$work/sharp.txt" "$work/pngs.txt" > "$work/default.txt" || true
for split in "$MODEL:default" "$SHARP_MODEL:sharp"; do
  list="$work/${split##*:}.txt"
  [ -s "$list" ] || continue
  "$VENV/bin/python" "$REPO/scripts/enhance-textures/upscale.py" \
    --model "${split%%:*}" --in "$SRC" --out "$PACK" --only "$list" "${wrap_args[@]}"
done

# 3b. Reshade the listed families in place, before the maps: the restored
# shading must also feed the generated normals and roughness.
for pat in "${RESHADE_FAMILIES[@]}"; do
  grep -iE "$pat" "$work/pngs.txt" || true
done | sort -u > "$work/reshade.txt"
if [ -s "$work/reshade.txt" ]; then
  "$VENV/bin/python" "$REPO/scripts/enhance-textures/reshade.py" \
    --src "$SRC" --in "$PACK" --only "$work/reshade.txt"
fi

# 4. Maps: a normal map per pack texture, then its roughness baked into that
# map's alpha, tilesets included (terrain reads availability off its per-layer
# flag bits, so the _n alpha is free to carry roughness). Regenerated every
# bake, so a re-upscaled diffuse never leaves a stale map behind.
"$VENV/bin/python" "$REPO/scripts/enhance-textures/normals.py" \
  --model "$REPO/benilla-config/texture-pack-models/1x-PBRify_NormalV3.pth" --dir "$PACK"
"$VENV/bin/python" "$REPO/scripts/enhance-textures/roughness.py" \
  --model "$REPO/benilla-config/texture-pack-models/1x-PBRify_RoughnessV2.pth" --dir "$PACK"

# 5. Encode: every pack PNG as a BC7 KTX2 beside it, which the loader prefers
# (the PNGs stay as the fallback for a half-converted pack). ctt (ctt-cli,
# MIT/Apache-2.0/Zlib): BC7, the full generated mip chain, zstd. Colour spaces
# are pinned linear on both sides so no byte is transfer-converted and the mip
# chain is filtered in gamma bytes, exactly as the engine generates a PNG's
# mips; the engine uploads the payload as Unorm whatever the container tags.
# Alpha is pinned opaque because our alpha is never transparency (a WMO's is a
# blend weight, a tileset's the sheen mask): under the straight default the
# encoder treats RGB beneath low alpha as don't-care and renders those
# surfaces black, while opaque filters and encodes every channel on its own
# and still carries the alpha bytes through.
# A base tileset diffuse with no _s specular sibling is a matte terrain layer:
# the engine's decoded path stomps its sheen mask (alpha) to 0 per texel,
# which BC7 blocks cannot take at runtime, so the stomp bakes in here via the
# alpha-zeroing swizzle. The pack's _s scope mirrors the chain's, so a missing
# sibling in the pack means a missing variant in the chain.
command -v ctt > /dev/null || { echo "bake: ctt not found (cargo install ctt-cli --locked)" >&2; exit 1; }
# Every file's encode is independent, so one job runs per core; ctt encodes a
# single file at a time. A failed job exits 255, which stops xargs from
# spawning more, and its own log file keeps the failure readable where one
# shared log would interleave.
encode_one() {
  png="$1"
  args=()
  src="$PACK/$png"
  log="$WORK/encode-logs/${png//\//_}.log"
  case "$png" in
    [Tt]ileset/*)
      # A terrain array has one mip-0 edge per tile, so a tileset below the pack's 1024 blocks
      # the whole tile's BC7 passthrough; the engine NEAREST-upsamples small sources on its
      # decoded path, and the bake does the same before encoding (Black is 16-64 after 4x).
      if [ "$("$VENV/bin/python" -I -c "from PIL import Image; import sys; print(Image.open(sys.argv[1]).width)" "$src")" -lt 1024 ]; then
        mkdir -p "$WORK/resized/$(dirname "$png")"
        "$VENV/bin/python" -I -c "
from PIL import Image; import sys
Image.open(sys.argv[1]).resize((1024, 1024), Image.NEAREST).save(sys.argv[2])" \
          "$src" "$WORK/resized/$png"
        src="$WORK/resized/$png"
      fi
      ;;
  esac
  case "$png" in
    *_n.png) ;; # a material map: unit-length normal in RGB, roughness in alpha, as-is
    [Tt]ileset/*)
      stem="${png%.png}"
      case "$stem" in
        *_[Ss]) ;; # the specular variant itself keeps its sheen-mask alpha
        *) [ -e "$PACK/${stem}_s.png" ] || args+=(--swizzle rgb0) ;;
      esac
      ;;
  esac
  # The guarded expansion keeps `set -u` happy on an empty array under bash 3.2.
  ctt "$src" -o "$PACK/${png%.png}.ktx2" -f bc7 --mipmap --zstd \
    --input-color-space linear --output-color-space linear --input-alpha opaque \
    ${args[@]+"${args[@]}"} \
    > /dev/null 2> "$log" \
    || { echo "bake: encode failed for $png:" >&2; tail -5 "$log" >&2; exit 255; }
}
export -f encode_one
export PACK VENV WORK="$work"
mkdir -p "$work/encode-logs"
# NUL-delimited: zone directories carry spaces ("Deadwind Pass"). Any job
# failure, 255 via encode_one or the child shell's own errexit, aborts.
(cd "$PACK" && find . -name '*.png' -print0) > "$work/encode-list0"
xargs -0 -n 1 -P "$(sysctl -n hw.ncpu)" \
  bash -c 'set -euo pipefail; encode_one "${1#./}" || exit 255' _ \
  < "$work/encode-list0" \
  || { echo "bake: encode failed, see above" >&2; exit 1; }
encoded=$(tr -cd '\0' < "$work/encode-list0" | wc -c | tr -d ' ')

baked=$(find "$PACK" -name '*.png' | wc -l | tr -d ' ')
echo "bake: $listed listed, $extracted extracted, $failed failed, $baked in pack ($encoded encoded), $((SECONDS - start))s"
