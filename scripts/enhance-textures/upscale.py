#!/usr/bin/env python3
"""Upscale a tree of PNG textures through one ESRGAN-family model (via spandrel).

Walks --in for .png files, upscales each by the model's own scale factor, and
writes RGBA PNGs to --out mirroring the directory layout. Alpha is handled
separately from RGB, and every image is padded before the model sees it:
wrap-around for tileable paths (Tileset/ plus any --wrap-prefix), mirror for
everything else.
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


def bleed_color(rgb: np.ndarray, alpha: np.ndarray) -> np.ndarray:
    """Fill fully transparent texels with nearby opaque colour.

    Transparent texels carry arbitrary (often black) RGB; upscaled, that colour
    smears into the opaque edge as a dark halo. Iterative dilation: each pass,
    every uncovered texel takes the mean of its covered 4-neighbours.
    """
    covered = alpha > 0
    if covered.all() or not covered.any():
        return rgb
    # A cutout mask reaches full opacity somewhere; WMO surfaces instead carry
    # a low-valued alpha (a spec or blend weight) over meaningful RGB, and
    # bleeding there would paint over the visible art.
    if alpha.max() < 1.0:
        return rgb
    rgb = rgb.copy()
    rgb[~covered] = 0.0
    weight = covered.astype(np.float32)
    # Each pass grows the covered region by one texel, so the longest run is
    # bounded by the image diagonal.
    for _ in range(max(rgb.shape[:2])):
        if weight.all():
            break
        acc = np.zeros_like(rgb)
        w = np.zeros_like(weight)
        for axis, shift in ((0, 1), (0, -1), (1, 1), (1, -1)):
            acc += np.roll(rgb, shift, axis=axis)
            w += np.roll(weight, shift, axis=axis)
        grow = (weight == 0) & (w > 0)
        rgb[grow] = acc[grow] / w[grow, None]
        weight[grow] = 1.0
    return rgb


def pad_mode(rel: Path, wrap_prefixes: tuple[str, ...]) -> str:
    # Tilesets repeat across the terrain and WMO wall/roof textures repeat
    # across building faces, so their true neighbourhood is the image itself
    # wrapped; anything else gets a seam-free mirror instead. Archive paths
    # mix cases, so the prefixes compare case-insensitively.
    rel_lower = rel.as_posix().lower()
    return "wrap" if rel_lower.startswith(wrap_prefixes) else "reflect"


def run_model(model, img: np.ndarray, device: torch.device) -> np.ndarray:
    """One HxWx3 float image in 0..1 through the model, same layout back."""
    t = torch.from_numpy(img.transpose(2, 0, 1)).unsqueeze(0).to(device)
    with torch.inference_mode():
        out = model(t)
    return out.squeeze(0).clamp(0, 1).cpu().numpy().transpose(1, 2, 0)


def upscale_alpha(model, alpha: np.ndarray, pad: int, mode: str, scale: int,
                  device: torch.device) -> np.ndarray:
    binary = np.isin(np.unique(np.round(alpha * 255)), (0.0, 255.0)).all()
    padded = np.pad(alpha, pad, mode=mode)
    if binary:
        # A cutout mask needs crisp edges, not invented detail: Lanczos then
        # re-threshold keeps it binary.
        h, w = padded.shape
        img = Image.fromarray((padded * 255).astype(np.uint8), "L")
        up = img.resize((w * scale, h * scale), Image.LANCZOS)
        return (np.asarray(up, dtype=np.float32) >= 128).astype(np.float32)
    gray3 = np.repeat(padded[:, :, None], 3, axis=2)
    return run_model(model, gray3, device).mean(axis=2)


def upscale_file(model, src: Path, dst: Path, rel: Path, scale: int,
                 device: torch.device, wrap_prefixes: tuple[str, ...]) -> None:
    img = np.asarray(Image.open(src).convert("RGBA"), dtype=np.float32) / 255.0
    rgb, alpha = img[:, :, :3], img[:, :, 3]
    h, w = alpha.shape
    # reflect padding cannot exceed the image extent minus one; tiny textures
    # just get what context they have.
    pad = min(PAD, h - 1, w - 1)
    mode = pad_mode(rel, wrap_prefixes)

    rgb = bleed_color(rgb, alpha)
    rgb_up = run_model(model, np.pad(rgb, ((pad, pad), (pad, pad), (0, 0)), mode=mode), device)
    alpha_up = upscale_alpha(model, alpha, pad, mode, scale, device)

    c = pad * scale
    rgb_up = rgb_up[c:c + h * scale, c:c + w * scale]
    alpha_up = alpha_up[c:c + h * scale, c:c + w * scale]

    out = np.dstack((rgb_up, alpha_up))
    out = (np.round(out * 255)).clip(0, 255).astype(np.uint8)
    dst.parent.mkdir(parents=True, exist_ok=True)
    Image.fromarray(out, "RGBA").save(dst)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--model", required=True, help="model weights (.safetensors or .pth)")
    ap.add_argument("--in", dest="in_dir", required=True, help="input directory of PNGs")
    ap.add_argument("--out", dest="out_dir", required=True, help="output directory")
    ap.add_argument("--device", default=None, help="torch device override (mps, cpu, ...)")
    ap.add_argument("--wrap-prefix", action="append", default=[],
                    help="path prefix (relative to --in, /-separated) whose textures "
                         "tile and get wrap padding, like Tileset/ always does; repeatable")
    ap.add_argument("--only", metavar="LIST",
                    help="file of /-separated paths relative to --in, one per line; "
                         "the walk keeps only these, so one source tree can be split "
                         "across models")
    args = ap.parse_args()
    wrap_prefixes = tuple(p.lower() for p in ["Tileset/", *args.wrap_prefix])

    device = torch.device(args.device) if args.device else torch.device(
        "mps" if torch.backends.mps.is_available() else "cpu")

    model = ModelLoader().load_from_file(args.model)
    if not isinstance(model, ImageModelDescriptor):
        raise SystemExit(f"{args.model} is not an image-to-image model")
    model = model.to(device).eval()
    scale = model.scale
    print(f"{Path(args.model).name}: {model.architecture.name}, {scale}x, on {device}")

    in_dir, out_dir = Path(args.in_dir), Path(args.out_dir)
    files = sorted(p for p in in_dir.rglob("*.png"))
    if args.only:
        keep = set(Path(args.only).read_text().splitlines()) - {""}
        files = [p for p in files if p.relative_to(in_dir).as_posix() in keep]
    if not files:
        raise SystemExit(f"no .png under {in_dir}")

    start = time.time()
    for i, src in enumerate(files, 1):
        rel = src.relative_to(in_dir)
        t0 = time.time()
        upscale_file(model, src, out_dir / rel, rel, scale, device, wrap_prefixes)
        print(f"[{i}/{len(files)}] {rel} ({time.time() - t0:.2f}s)")
    total = time.time() - start
    print(f"{len(files)} textures in {total:.1f}s ({total / len(files):.2f}s each)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
