#!/usr/bin/env bash
# The fork's iteration shots (docs/METHOD.md, "This is a fork"): one unattended login per
# landmark, a GM `.tele` there, a parked camera, one PNG of the window.
#
#   scripts/enhanced-shots.sh <name>        # -> target/enhanced/<name>/<landmark>.png
#   scripts/enhanced-shots.sh <name> off    # the same with every enhancement off: the baseline
#
# Needs a 1.12.1 server that knows `.tele` on WOW_HOST (thrall: `just servers`). The enhancements
# switched on are the lines of scripts/enhanced.env, which each iteration's commit appends to, so
# a tag shoots its own stack.
# The shots are rendered game art and stay under the gitignored target/.
set -euo pipefail
cd "$(dirname "$0")/.."

name="${1:?usage: enhanced-shots.sh <name> [off]}"
if [ "${2:-}" != off ]; then
  set -a
  # shellcheck source=/dev/null
  . scripts/enhanced.env
  set +a
fi
out="target/enhanced/$name"
mkdir -p "$out"

export WOW_DATA="${WOW_DATA:-$PWD/WoW/Data}"
export WOW_HOST="${WOW_HOST:-127.0.0.1:3724}"
export WOW_USER="${WOW_USER:-ADMIN}"
export WOW_PASS="${WOW_PASS:-admin}"
export WOW_CHAR="${WOW_CHAR:-Thrall}"
export WOW_REALM="${WOW_REALM:-Thrall}"
export WOW_UNATTENDED=1
export WOW_NOSOUND=1
# The hour is pinned (minute of the day), so two iterations differ by the tweak and not the sun.
export WOW_CLOCK="${WOW_CLOCK:-780}"

# landmark | camera pose "<yaw>,<pitch>,<dist>": the framing is part of the comparison, so a pose
# changes only together with a reshoot of every iteration.
shots=(
  "orgrimmar|0,8,14"
  "razor hill|180,12,22"
  "the crossroads|0,8,14"
)

cargo build --release -q -p benilla

for shot in "${shots[@]}"; do
  place="${shot%%|*}"
  pose="${shot##*|}"
  file="$out/${place// /-}.png"
  rm -f "$file"
  echo "shot: $place -> $file"
  # The world takes about 20 s to load; the teleport's own load is waited out before the shutter.
  WOW_PROBE_CHAT=".tele $place" WOW_PROBE_CHAT_AT=22 \
    WOW_PROBE_CAM="$pose@24" \
    WOW_LIVE_SHOT="$PWD/$file" WOW_LIVE_SHOT_AT=50 \
    WOW_PROBE_EXIT_AT=58 \
    target/release/benilla >"$out/${place// /-}.log" 2>&1 || echo "  run exited non-zero, see the log"
  [ -f "$file" ] || echo "  NO SHOT for $place"
done
