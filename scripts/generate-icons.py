#!/usr/bin/env python3
"""Generate IrisPick app and tray icons.

The master mark is a gradient "P" whose bowl is an iris ring with a coral
pupil.  Requires Pillow and NumPy (development-only; not needed to build).
"""

from __future__ import annotations

import io
import math
import struct
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "apps" / "irispick" / "assets"
MAC_ASSETS = ROOT / "crates" / "iris-platform-mac" / "assets"
LINUX_ASSETS = ROOT / "crates" / "iris-platform-linux" / "assets"
LINUX_ICON_SIZES = (16, 24, 32, 48, 64, 128, 256, 512)
LINUX_APP_ID = "io.github.irispick.IrisPick"

MASTER_SIZE = 1024
SUPERSAMPLE = 2


def lin_gradient(size, c0, c1, angle=45):
    w, h = size
    y, x = np.mgrid[0:h, 0:w].astype(np.float32)
    a = math.radians(90 + angle)
    t = x * math.cos(a) + y * math.sin(a)
    t = (t - t.min()) / (t.max() - t.min() + 1e-6)
    c0 = np.array(c0, dtype=np.float32)
    c1 = np.array(c1, dtype=np.float32)
    arr = c0[None, None, :] + (c1 - c0)[None, None, :] * t[..., None]
    return Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGB")


def squircle_mask(size, margin=0.075, n=4.6):
    w, h = size
    y, x = np.mgrid[0:h, 0:w].astype(np.float32)
    cx, cy = (w - 1) / 2, (h - 1) / 2
    r = (1 - margin) * w / 2
    d = (np.abs((x - cx) / r) ** n + np.abs((y - cy) / r) ** n) ** (1 / n)
    return Image.fromarray((np.clip((1.0 - d) * 140, 0, 1) * 255).astype(np.uint8), "L")


def radial_glow(size, center, radius, color, strength=1.0):
    w, h = size
    y, x = np.mgrid[0:h, 0:w].astype(np.float32)
    d = np.sqrt((x - center[0]) ** 2 + (y - center[1]) ** 2) / radius
    alpha = np.clip(1 - d, 0, 1) ** 2 * strength
    rgba = np.zeros((h, w, 4), dtype=np.uint8)
    rgba[..., 0:3] = color
    rgba[..., 3] = (alpha * 255).astype(np.uint8)
    return Image.fromarray(rgba, "RGBA")


def paste_mask(canvas, color_img, mask):
    if isinstance(color_img, tuple):
        color = color_img if len(color_img) == 4 else color_img + (255,)
        layer = Image.new("RGBA", canvas.size, color)
    elif color_img.mode == "RGB":
        layer = color_img.convert("RGBA")
    else:
        layer = color_img
    canvas.alpha_composite(
        Image.composite(layer, Image.new("RGBA", canvas.size, (0, 0, 0, 0)), mask)
    )


def shape_mask(size, draw_fn):
    size = (size, size) if isinstance(size, int) else size
    mask = Image.new("L", size, 0)
    draw_fn(ImageDraw.Draw(mask))
    return mask


def ellipse_mask(size, cx, cy, rx, ry=None):
    ry = rx if ry is None else ry
    return shape_mask(
        size, lambda d: d.ellipse((cx - rx, cy - ry, cx + rx, cy + ry), fill=255)
    )


def diff_mask(a, b):
    return Image.fromarray(
        np.clip(np.array(a, dtype=np.int16) - np.array(b, dtype=np.int16), 0, 255).astype(
            np.uint8
        ),
        "L",
    )


def clip_mask(mask, clip):
    return Image.fromarray(
        (np.array(mask, dtype=np.uint16) * np.array(clip, dtype=np.uint16) // 255).astype(
            np.uint8
        ),
        "L",
    )


def add_shadow(canvas, mask, blur, dy, alpha):
    shadow = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    shadow.paste(Image.new("RGBA", canvas.size, (0, 0, 0, alpha)), (0, int(dy)), mask)
    canvas.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(blur)))


def make_mark(size, tray=False):
    canvas = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    if tray:
        bg = lin_gradient((size, size), (13, 17, 35), (31, 40, 78), 55).convert("RGBA")
        bg = Image.alpha_composite(
            bg, radial_glow((size, size), (size * 0.32, size * 0.22), size * 0.7, (95, 120, 255), 0.55)
        )
        tile = squircle_mask((size, size), margin=0.035, n=4.4)
        canvas.alpha_composite(
            Image.composite(bg, Image.new("RGBA", (size, size), (0, 0, 0, 0)), tile)
        )
        stem_w, stem_x, stem_top, stem_bot = 0.118 * size, 0.255 * size, 0.215 * size, 0.790 * size
        bcx, bcy, radius, width, dot_r = 0.515 * size, 0.415 * size, 0.225 * size, 0.105 * size, 0.064 * size
    else:
        bg = lin_gradient((size, size), (9, 12, 25), (24, 30, 58), 55).convert("RGBA")
        bg = Image.alpha_composite(
            bg, radial_glow((size, size), (size * 0.29, size * 0.21), size * 0.55, (78, 104, 255), 0.58)
        )
        bg = Image.alpha_composite(
            bg, radial_glow((size, size), (size * 0.80, size * 0.86), size * 0.50, (45, 190, 220), 0.18)
        )
        tile = squircle_mask((size, size), margin=0.078, n=4.6)
        canvas.alpha_composite(
            Image.composite(bg, Image.new("RGBA", (size, size), (0, 0, 0, 0)), tile)
        )
        inner = squircle_mask((size, size), margin=0.084, n=4.6)
        rim = diff_mask(tile, inner)
        rim_rgba = np.zeros((size, size, 4), dtype=np.uint8)
        rim_rgba[..., 0:3] = (190, 205, 255)
        rim_rgba[..., 3] = (
            np.array(rim, dtype=np.float32) * 0.35 * np.linspace(1.0, 0.18, size)[:, None]
        ).astype(np.uint8)
        canvas.alpha_composite(Image.fromarray(rim_rgba, "RGBA"))
        stem_w, stem_x, stem_top, stem_bot = 0.102 * size, 0.295 * size, 0.230 * size, 0.780 * size
        bcx, bcy, radius, width, dot_r = 0.505 * size, 0.424 * size, 0.198 * size, 0.088 * size, 0.057 * size

    stem = shape_mask(
        size,
        lambda d: d.rounded_rectangle(
            (stem_x, stem_top, stem_x + stem_w, stem_bot), radius=stem_w * 0.5, fill=255
        ),
    )
    outer = ellipse_mask(size, bcx, bcy, radius)
    inner = ellipse_mask(size, bcx, bcy, radius - width)
    ring = diff_mask(outer, inner)
    stem_clean = diff_mask(stem, inner)
    mark = Image.fromarray(
        np.maximum(np.array(stem_clean), np.array(ring)).astype(np.uint8), "L"
    )
    add_shadow(canvas, mark, blur=0.018 * size, dy=0.012 * size, alpha=140)
    paste_mask(
        canvas,
        lin_gradient((size, size), (244, 249, 255), (166, 184, 255), angle=0).convert("RGBA"),
        stem_clean,
    )
    paste_mask(
        canvas,
        lin_gradient((size, size), (63, 225, 236), (124, 126, 248), angle=15).convert("RGBA"),
        ring,
    )
    dot = ellipse_mask(size, bcx, bcy, dot_r)
    add_shadow(canvas, dot, blur=0.008 * size, dy=0.004 * size, alpha=90)
    paste_mask(
        canvas,
        lin_gradient((size, size), (255, 166, 118), (255, 72, 118), angle=25).convert("RGBA"),
        dot,
    )
    spec = ellipse_mask(size, bcx - dot_r * 0.28, bcy - dot_r * 0.30, dot_r * 0.22)
    paste_mask(canvas, (255, 235, 225, 150), clip_mask(spec, dot))
    return canvas


def make_tray_template(size=720):
    """Monochrome menu-bar template: black shape with alpha."""
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    stem_w, stem_x, stem_top, stem_bot = 0.17 * size, 0.20 * size, 0.16 * size, 0.86 * size
    bcx, bcy, radius, width, dot_r = 0.56 * size, 0.40 * size, 0.28 * size, 0.13 * size, 0.075 * size
    stem = shape_mask(
        size,
        lambda d: d.rounded_rectangle(
            (stem_x, stem_top, stem_x + stem_w, stem_bot), radius=stem_w * 0.5, fill=255
        ),
    )
    outer = ellipse_mask(size, bcx, bcy, radius)
    inner = ellipse_mask(size, bcx, bcy, radius - width)
    ring = diff_mask(outer, inner)
    stem_clean = diff_mask(stem, inner)
    mark = Image.fromarray(
        np.maximum(np.array(stem_clean), np.array(ring)).astype(np.uint8), "L"
    )
    dot = ellipse_mask(size, bcx, bcy, dot_r)
    alpha = Image.fromarray(np.maximum(np.array(mark), np.array(dot)).astype(np.uint8), "L")
    img.paste(Image.new("RGBA", (size, size), (0, 0, 0, 255)), (0, 0), alpha)
    return img


def write_icns(path: Path, master: Image.Image):
    chunks = [
        (b"icp4", 16),
        (b"icp5", 32),
        (b"icp6", 64),
        (b"ic07", 128),
        (b"ic08", 256),
        (b"ic09", 512),
        (b"ic10", 1024),
        (b"ic11", 32),
        (b"ic12", 64),
        (b"ic13", 256),
        (b"ic14", 512),
    ]
    data = []
    for kind, size in chunks:
        buf = io.BytesIO()
        master.resize((size, size), Image.LANCZOS).save(buf, "PNG")
        body = buf.getvalue()
        data.append((kind, body))
    toc_len = 8 + 8 * len(data)
    total = 8 + toc_len + sum(8 + len(body) for _, body in data)
    out = bytearray(b"icns")
    out += struct.pack(">I", total)
    out += b"TOC "
    out += struct.pack(">I", toc_len)
    for kind, body in data:
        out += kind + struct.pack(">I", 8 + len(body))
    for kind, body in data:
        out += kind + struct.pack(">I", 8 + len(body)) + body
    path.write_bytes(out)


def main():
    ASSETS.mkdir(parents=True, exist_ok=True)
    MAC_ASSETS.mkdir(parents=True, exist_ok=True)
    LINUX_ASSETS.mkdir(parents=True, exist_ok=True)

    master = make_mark(MASTER_SIZE * SUPERSAMPLE).resize(
        (MASTER_SIZE, MASTER_SIZE), Image.LANCZOS
    )
    master.save(ASSETS / "IrisPick-1024.png", optimize=True)
    for size in LINUX_ICON_SIZES:
        icon = (
            LINUX_ASSETS
            / "icons"
            / "hicolor"
            / f"{size}x{size}"
            / "apps"
            / f"{LINUX_APP_ID}.png"
        )
        icon.parent.mkdir(parents=True, exist_ok=True)
        master.resize((size, size), Image.LANCZOS).save(icon, optimize=True)
    write_icns(ASSETS / "IrisPick.icns", master)
    master.save(
        ASSETS / "IrisPick.ico",
        format="ICO",
        sizes=[(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64), (128, 128), (256, 256)],
    )

    tray = make_mark(512, tray=True).resize((256, 256), Image.LANCZOS)
    tray.save(
        ASSETS / "IrisPick-tray.ico",
        format="ICO",
        sizes=[(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64)],
    )

    template = make_tray_template()
    template.resize((18, 18), Image.LANCZOS).save(MAC_ASSETS / "tray-template.png", optimize=True)
    template.resize((36, 36), Image.LANCZOS).save(
        MAC_ASSETS / "tray-template@2x.png", optimize=True
    )
    template.resize((36, 36), Image.LANCZOS).save(
        LINUX_ASSETS / "tray-template@2x.png", optimize=True
    )


if __name__ == "__main__":
    main()
