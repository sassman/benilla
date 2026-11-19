#!/usr/bin/env bash
# bake.sh - the whole texture-pack bake as one command, per
# docs/ENHANCED_ASSETS.md "The pipeline": extract list -> decode -> upscale
# -> pack. Reruns are full rebakes: the pack is derived state, never edited.
set -euo pipefail

# --- config -----------------------------------------------------------------
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
DATA="${WOW_DATA:-$REPO/WoW/Data}"                 # the player's install, read-only
SRC="$REPO/benilla-config/texture-pack-src"       # decoded PNGs + manifest.json
PACK="$REPO/benilla-config/texture-pack"          # what WOW_ENH_TEXTURE_PACK points at
MODEL="$REPO/benilla-config/texture-pack-models/4x_foolhardy_Remacri.pth"
# A python with scripts/enhance-textures/requirements.txt installed.
VENV="${BAKE_VENV:-$REPO/scripts/enhance-textures/.venv}"

# What goes in the pack: case-insensitive grep -E patterns over the chain
# listing (archive paths, backslash-separated). One line per scope.
CATEGORIES=(
  '^Tileset\\(Durotar|Barrens)\\[^\\]+\.blp$'              # pilot: the zones' terrain
  '^World\\Kalimdor\\Orgrimmar\\PassiveDoodads\\.*\.blp$'  # pilot: Orgrimmar props
  # orc architecture by name: every orc-named surface in the WMO texture families
  '^Dungeons\\Textures\\(walls|roof|floor|trim|ceiling|rock|wood|metal|decoration|devices|windows)\\[^\\]*orc[^\\]*\.blp$'
)

# WMO roots whose referenced textures join the set: the landmark scenes'
# buildings also pull shared troll, goblin and dragon surfaces that no orc
# name pattern finds, so the scope comes from the models themselves (MOTX).
WMO_ROOTS=(
  'World\wmo\Kalimdor\Ogrimmar\Ogrimmar.wmo'
  'World\wmo\Kalimdor\Buildings\OrcHut\OrcHut.wmo'
  'World\wmo\Kalimdor\Buildings\OrcTower\OrcTower.wmo'
  'World\wmo\Kalimdor\Buildings\OrcGreatHall\OrcGreatHall.wmo'
  'World\wmo\Kalimdor\Buildings\OrcInn\OrcInn.wmo'
  'World\wmo\Kalimdor\Buildings\OrcBarracks\OrcBarracks.wmo'
  'World\wmo\Kalimdor\Buildings\OrcBlacksmith\orcblacksmith.wmo'
  'World\wmo\Kalimdor\Buildings\OrcMedium\OrcMedium.wmo'
  'World\wmo\Kalimdor\Buildings\OrcKennel\OrcKennel.wmo'
  'World\wmo\Kalimdor\Buildings\OrcMageTower\OrcMageTower.wmo'
  'World\wmo\Kalimdor\Buildings\OrcFortress\OrcFortress.wmo'
)

# Pack paths that tile across building faces, so the upscaler wrap-pads them
# like tilesets. Windows, decoration and devices are cutouts and emblems, not
# repeating surfaces, and keep the default mirror pad.
WRAP_PREFIXES=(
  'Dungeons/Textures/walls/'
  'Dungeons/Textures/roof/'
  'Dungeons/Textures/floor/'
  'Dungeons/Textures/trim/'
  'Dungeons/Textures/ceiling/'
  'Dungeons/Textures/rock/'
  'Dungeons/Textures/wood/'
  'Dungeons/Textures/metal/'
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

# The WMO roots' own texture lists, resolved case-insensitively against the
# chain listing so the manifest carries the archive's spelling.
: > "$work/refs.txt"
for root in "${WMO_ROOTS[@]}"; do
  "$extract" "$DATA" extract "$root" "$work/root.wmo" > /dev/null
  strings "$work/root.wmo" | grep -iE '\.blp$' >> "$work/refs.txt" || true
done
awk 'NR==FNR { want[tolower($0)] = 1; next }
     tolower($0) in want' "$work/refs.txt" "$work/blps.txt" > "$work/by-wmo.txt"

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
wrap_args=()
for p in "${WRAP_PREFIXES[@]}"; do wrap_args+=(--wrap-prefix "$p"); done
"$VENV/bin/python" "$REPO/scripts/enhance-textures/upscale.py" \
  --model "$MODEL" --in "$SRC" --out "$PACK" "${wrap_args[@]}"

baked=$(find "$PACK" -name '*.png' | wc -l | tr -d ' ')
echo "bake: $listed listed, $extracted extracted, $failed failed, $baked in pack, $((SECONDS - start))s"
