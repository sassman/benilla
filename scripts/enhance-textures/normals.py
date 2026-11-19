#!/usr/bin/env python3
"""Generate tangent-space normal maps for a texture pack (via spandrel).

Walks --dir for .png files, runs each through a 1x normal-map model (PBRify
NormalV3: SPAN, RGB in, RGB normal out), and writes <stem><suffix>.png next to
each source. The alpha channel never reaches the model: where it is 0 the RGB
is cutout garbage, so those texels get the neutral tangent normal instead.
"""

import argparse
import sys
import time
from pathlib import Path

import numpy as np
import torch
from PIL import Image
from spandrel import ImageModelDescriptor, ModelLoader

PAD = 16  # texels of context around the image so the model never sees a hard border
NEUTRAL = (128, 128, 255)  # the flat tangent normal (0, 0, 1) encoded as RGB


def pad_mode(rel: Path) -> str:
    # Tilesets repeat across the terrain, so their true neighbourhood is the
    # image itself wrapped; anything else gets a seam-free mirror instead.
    # Archive paths mix cases, so the prefix compares case-insensitively.
    return "wrap" if rel.as_posix().lower().startswith("tileset/") else "reflect"


def run_model(model, img: np.ndarray, device: torch.device) -> np.ndarray:
    """One HxWx3 float image in 0..1 through the model, same layout back."""
    t = torch.from_numpy(img.transpose(2, 0, 1)).unsqueeze(0).to(device)
    with torch.inference_mode():
        out = model(t)
    return out.squeeze(0).clamp(0, 1).cpu().numpy().transpose(1, 2, 0)


def normal_for_file(model, src: Path, dst: Path, rel: Path,
                    device: torch.device) -> None:
    img = np.asarray(Image.open(src).convert("RGBA"), dtype=np.float32) / 255.0
    rgb, alpha = img[:, :, :3], img[:, :, 3]
    h, w = alpha.shape
    # reflect padding cannot exceed the image extent minus one; tiny textures
    # just get what context they have.
    pad = min(PAD, h - 1, w - 1)
    mode = pad_mode(rel)

    out = run_model(model, np.pad(rgb, ((pad, pad), (pad, pad), (0, 0)), mode=mode), device)
    out = out[pad:pad + h, pad:pad + w]

    n = out * 2.0 - 1.0
    opaque = alpha > 0
    # The model's mean drifts slightly off centre, which would tilt every flat
    # surface the same way; a texture's average tilt must be zero, so the mean
    # x/y (over texels whose RGB is real, not cutout fill) is subtracted.
    if opaque.any():
        n[:, :, 0] -= n[:, :, 0][opaque].mean()
        n[:, :, 1] -= n[:, :, 1][opaque].mean()
    # Tangent normals point out of the surface; a negative z is model noise.
    n[:, :, 2] = np.maximum(n[:, :, 2], 0.0)
    # Renormalize to unit length - the model's channels do not come back as a
    # unit vector, and shading math assumes one.
    n /= np.maximum(np.linalg.norm(n, axis=2, keepdims=True), 1e-6)

    buf = np.round((n + 1.0) / 2.0 * 255).clip(0, 255).astype(np.uint8)
    buf[~opaque] = NEUTRAL
    dst.parent.mkdir(parents=True, exist_ok=True)
    Image.fromarray(buf, "RGB").save(dst)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--model", required=True, help="model weights (.safetensors or .pth)")
    ap.add_argument("--dir", dest="in_dir", required=True,
                    help="texture pack directory, written in place")
    ap.add_argument("--suffix", default="_n",
                    help="appended to each stem for the output file (default _n)")
    ap.add_argument("--only", metavar="LIST",
                    help="file of /-separated paths relative to --dir, one per line; "
                         "the walk keeps only these, so a partial re-bake regenerates "
                         "just its own maps")
    args = ap.parse_args()

    device = torch.device("mps" if torch.backends.mps.is_available() else "cpu")

    model = ModelLoader().load_from_file(args.model)
    if not isinstance(model, ImageModelDescriptor):
        raise SystemExit(f"{args.model} is not an image-to-image model")
    if model.scale != 1:
        # The map is written beside its source at the same size; a scaling
        # model would silently desync the two.
        raise SystemExit(f"{args.model} is {model.scale}x, need a 1x model")
    model = model.to(device).eval()
    print(f"{Path(args.model).name}: {model.architecture.name}, 1x, on {device}")

    in_dir = Path(args.in_dir)
    # Maps written by an earlier run end in the suffix and are not sources.
    files = sorted(p for p in in_dir.rglob("*.png")
                   if not p.stem.endswith(args.suffix))
    if args.only:
        keep = set(Path(args.only).read_text().splitlines()) - {""}
        files = [p for p in files if p.relative_to(in_dir).as_posix() in keep]
    if not files:
        raise SystemExit(f"no source .png under {in_dir}")

    start = time.time()
    for i, src in enumerate(files, 1):
        rel = src.relative_to(in_dir)
        dst = src.with_stem(src.stem + args.suffix)
        t0 = time.time()
        normal_for_file(model, src, dst, rel, device)
        print(f"[{i}/{len(files)}] {rel} -> {dst.name} ({time.time() - t0:.2f}s)")
    total = time.time() - start
    print(f"{len(files)} normal maps in {total:.1f}s ({total / len(files):.2f}s each)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
