#!/usr/bin/env python3
"""Bake generated roughness into a texture pack's material maps (via spandrel).

Walks --dir for diffuse .png files, runs each through a 1x roughness model
(PBRify RoughnessV2: SPAN, RGB in, grayscale roughness out, white = rough) and
writes the result into the alpha channel of the <stem>_n.png beside it, so
roughness rides the normal map's unused alpha and costs the engine no binding
of its own. Alpha 255 is reserved for "no roughness baked" - the engine keeps
its brightness guess there - so real values clamp a margin below it, leaving
the BC7 encode room to wobble without crossing into the sentinel. Tilesets
wrap-pad like normals.py, since they repeat across the terrain, and keep
measured values under a zero alpha: theirs is a sheen mask over real colour,
not a cutout.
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
SENTINEL = 255  # alpha meaning "no roughness": the engine falls back to its guess
ROUGH_MAX = 247  # the clamp that keeps encoder wobble clear of the sentinel


def is_tileset(rel: Path) -> bool:
    # Archive paths mix cases, so the prefix compares case-insensitively.
    return rel.as_posix().lower().startswith("tileset/")


def run_model(model, img: np.ndarray, device: torch.device) -> np.ndarray:
    """One HxWx3 float image in 0..1 through the model, same layout back."""
    t = torch.from_numpy(img.transpose(2, 0, 1)).unsqueeze(0).to(device)
    with torch.inference_mode():
        out = model(t)
    return out.squeeze(0).clamp(0, 1).cpu().numpy().transpose(1, 2, 0)


def roughness_for_file(model, src: Path, nmap: Path, rel: Path,
                       device: torch.device) -> None:
    img = np.asarray(Image.open(src).convert("RGBA"), dtype=np.float32) / 255.0
    rgb, alpha = img[:, :, :3], img[:, :, 3]
    h, w = alpha.shape
    # Padding cannot exceed the image extent minus one; tiny textures just get
    # what context they have. Tilesets repeat across the terrain, so their true
    # neighbourhood is the image itself wrapped; anything else mirror-pads.
    pad = min(PAD, h - 1, w - 1)
    mode = "wrap" if is_tileset(rel) else "reflect"

    out = run_model(model, np.pad(rgb, ((pad, pad), (pad, pad), (0, 0)), mode=mode), device)
    r = out[pad:pad + h, pad:pad + w].mean(axis=2)

    buf = np.round(r * 255).clip(0, ROUGH_MAX).astype(np.uint8)
    # Where alpha is 0 the RGB is cutout garbage; those texels carry no data.
    # Except on tilesets: their alpha is the sheen mask over real colour.
    if not is_tileset(rel):
        buf[alpha == 0] = SENTINEL

    nm = Image.open(nmap).convert("RGB")
    if nm.size != (w, h):
        raise SystemExit(f"{nmap} is {nm.size}, its diffuse {(w, h)}: stale map, re-run normals.py")
    nm.putalpha(Image.fromarray(buf, "L"))
    nm.save(nmap)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--model", required=True, help="model weights (.safetensors or .pth)")
    ap.add_argument("--dir", dest="in_dir", required=True,
                    help="texture pack directory; the _n maps beside each diffuse are rewritten")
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
        # The roughness lands in the map beside its source at the same size; a
        # scaling model would silently desync the two.
        raise SystemExit(f"{args.model} is {model.scale}x, need a 1x model")
    model = model.to(device).eval()
    print(f"{Path(args.model).name}: {model.architecture.name}, 1x, on {device}")

    in_dir = Path(args.in_dir)
    # Sources are the diffuse textures, not the _n maps they feed.
    files = sorted(p for p in in_dir.rglob("*.png")
                   if not p.stem.endswith("_n"))
    if args.only:
        keep = set(Path(args.only).read_text().splitlines()) - {""}
        files = [p for p in files if p.relative_to(in_dir).as_posix() in keep]
    if not files:
        raise SystemExit(f"no source .png under {in_dir}")

    start = time.time()
    done = 0
    for i, src in enumerate(files, 1):
        rel = src.relative_to(in_dir)
        nmap = src.with_stem(src.stem + "_n")
        if not nmap.exists():
            print(f"[{i}/{len(files)}] {rel}: no {nmap.name}, run normals.py first - skipped")
            continue
        t0 = time.time()
        roughness_for_file(model, src, nmap, rel, device)
        done += 1
        print(f"[{i}/{len(files)}] {rel} -> {nmap.name} alpha ({time.time() - t0:.2f}s)")
    total = time.time() - start
    print(f"{done} roughness maps in {total:.1f}s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
