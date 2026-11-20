#!/usr/bin/env python3
"""Restore the source's local shading on upscaled textures (luminance transfer).

On painted-shading organic tiles the upscaler lifts the deep shadow pockets -
micro-contrast loss - so the surface flattens in game. Walks --only (paths
relative to --in), and for each rewrites the upscaled PNG in place:

    gain = blur(gray(src NEAREST-upscaled)) / blur(gray(upscale))
    out  = upscale * gain            (RGB only; alpha stays byte-identical)

The blur keeps the upscaler's clean texels and moves only the low-frequency
brightness field back to the source's, which is where the shadow web lives.
"""

import argparse
import sys
import time
from pathlib import Path

import numpy as np
import torch
import torch.nn.functional as F
from PIL import Image

SIGMA = 6  # the brightness field's scale: wide enough to spare texel detail
PAD = 4 * SIGMA  # blur support; past it the kernel's tail no longer matters
# Near-black regions blur to near-zero luminance and the quotient blows out;
# the clamp bounds the correction to what a shading difference can plausibly be.
GAIN_MIN, GAIN_MAX = 0.25, 4.0


def pad_mode(rel: Path) -> str:
    # Tilesets repeat across the terrain, so their true neighbourhood is the
    # image itself wrapped; anything else gets a seam-free mirror instead.
    # Archive paths mix cases, so the prefix compares case-insensitively.
    return "wrap" if rel.as_posix().lower().startswith("tileset/") else "reflect"


# A separable Gaussian in float: an 8-bit blur would quantize the gain
# quotient exactly where it matters, in the near-black shadow pockets.
_X = np.arange(-PAD, PAD + 1, dtype=np.float32)
_KERNEL = torch.from_numpy(np.exp(-_X**2 / (2 * SIGMA**2)) / np.exp(-_X**2 / (2 * SIGMA**2)).sum())


def blurred_luma(rgb: np.ndarray, mode: str) -> np.ndarray:
    """HxWx3 float 0..1 -> HxW blurred luminance, edges padded per `mode`."""
    luma = rgb @ np.array([0.2126, 0.7152, 0.0722], dtype=np.float32)
    t = torch.from_numpy(np.pad(luma, PAD, mode=mode))[None, None]
    t = F.conv2d(t, _KERNEL.view(1, 1, -1, 1))
    t = F.conv2d(t, _KERNEL.view(1, 1, 1, -1))
    return t[0, 0].numpy()


def reshade_file(src: Path, dst: Path, rel: Path) -> None:
    up = np.asarray(Image.open(dst).convert("RGBA"), dtype=np.float32) / 255.0
    h, w = up.shape[:2]
    with Image.open(src) as s:
        ref = s.convert("RGB").resize((w, h), Image.NEAREST)
    ref = np.asarray(ref, dtype=np.float32) / 255.0

    mode = pad_mode(rel)
    gain = blurred_luma(ref, mode) / np.maximum(blurred_luma(up[:, :, :3], mode), 1e-4)
    np.clip(gain, GAIN_MIN, GAIN_MAX, out=gain)

    rgb = np.clip(up[:, :, :3] * gain[:, :, None], 0.0, 1.0)
    out = np.dstack((rgb, up[:, :, 3]))
    out = np.round(out * 255).clip(0, 255).astype(np.uint8)
    Image.fromarray(out, "RGBA").save(dst)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--src", required=True, help="vanilla source directory of PNGs")
    ap.add_argument("--in", dest="in_dir", required=True,
                    help="upscaled pack directory, rewritten in place")
    ap.add_argument("--only", required=True, metavar="LIST",
                    help="file of /-separated paths relative to --in, one per line; "
                         "reshading is per-family and opt-in, so there is no "
                         "whole-tree walk")
    args = ap.parse_args()

    src_dir, in_dir = Path(args.src), Path(args.in_dir)
    rels = [Path(line) for line in Path(args.only).read_text().splitlines() if line]
    if not rels:
        print("0 textures reshaded (empty list)")
        return 0

    start = time.time()
    for i, rel in enumerate(rels, 1):
        src, dst = src_dir / rel, in_dir / rel
        if not src.exists() or not dst.exists():
            raise SystemExit(f"{rel}: missing {'source' if not src.exists() else 'upscale'}")
        t0 = time.time()
        reshade_file(src, dst, rel)
        print(f"[{i}/{len(rels)}] {rel} ({time.time() - t0:.2f}s)")
    total = time.time() - start
    print(f"{len(rels)} textures reshaded in {total:.1f}s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
