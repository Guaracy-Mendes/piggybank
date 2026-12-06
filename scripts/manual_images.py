#!/usr/bin/env python3
"""Shrinks the user-manual screenshots (docs/manual/imagens) to 256-colour PNGs. UI captures are flat colour and text,
so a palette keeps them sharp at about 40% of the size. Run by `make manual-screenshots` after the capture."""
from __future__ import annotations
import sys
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]


def main() -> None:
    folder = ROOT / "docs/manual/imagens"
    before = after = 0
    for path in sorted(folder.glob("*.png")):
        before += path.stat().st_size
        image = Image.open(path).convert("RGB")
        image.quantize(colors=256, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE).save(path, optimize=True)
        after += path.stat().st_size
    if not before:
        sys.exit("no screenshots in docs/manual/imagens; run the capture first")
    print(f"manual screenshots: {before // 1024} KB -> {after // 1024} KB")


if __name__ == "__main__":
    main()
