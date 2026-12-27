"""Draws RustyWallpaper's app icon and writes the logo files the repo ships:

    assets-logo/png/mark-{16,24,32,64,128,256,512,1024}.png
    assets-logo/png/mark-small-{16,24,32}.png
    assets-logo/rustywallpaper.ico        (16 ... 256)
    assets-logo/rustywallpaper-mark.svg   (the vector mark)
    assets-logo/rustywallpaper-lockup-for-{dark,light}.svg  (mark + wordmark)

Run from the repository root: python tools/make_icon.py

The art is the `r5` design in the default blue: a rounded tile, a white screen
frame, a cog with a hub hole, its right half tinted pale blue. The geometry is
written in a 512-unit square and mirrors `src/icon_art.rs`, which draws the same
designs at runtime for the studio, the selector and the tray; a Rust test keeps
the default master (`mark-512.png`) in step with it.
"""

from __future__ import annotations

import re
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
LOGO = ROOT / "assets-logo"

DESIGN = "r5"
COLOR = "#3F8FE8"

PALETTES = {
    "blue": ("#8BD3FF", "#3F8FE8", "#FFFFFF"),
    "cyan": ("#22C7FF", "#0A86D6", "#FFFFFF"),
    "teal": ("#2DD4BF", "#0F8F86", "#FFFFFF"),
    "coral": ("#FFA36B", "#F2545B", "#FFFFFF"),
    "honey": ("#FFD771", "#FFB020", "#4A2C12"),
    "deep": ("#12343B", "#0B1F24", "#5EEAD4"),
}


def hex_rgb(h: str):
    h = h.lstrip("#")
    return (int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16))


def palette_for(color: str | None):
    """(top, bottom, ink) for a bottom colour hex; the named presets keep their exact pair."""
    col = (color or COLOR).upper()
    for _name, (top, bottom, ink) in PALETTES.items():
        if bottom.upper() == col:
            return hex_rgb(top), hex_rgb(bottom), hex_rgb(ink)
    bottom = hex_rgb(col)
    top = tuple(round(c + (255 - c) * 0.40) for c in bottom)
    lum = (0.2126 * bottom[0] + 0.7152 * bottom[1] + 0.0722 * bottom[2]) / 255.0
    ink = (31, 26, 23) if lum > 0.62 else (255, 255, 255)
    return top, bottom, ink


def _grid(size: int):
    step = 512.0 / size
    ys, xs = np.mgrid[0:size, 0:size]
    return (
        (xs.astype(np.float32) + 0.5) * step,
        (ys.astype(np.float32) + 0.5) * step,
        step,
    )


def sd_round_box(px, py, cx, cy, hx, hy, r):
    r = min(r, hx, hy)
    dx = np.abs(px - cx) - (hx - r)
    dy = np.abs(py - cy) - (hy - r)
    outside = np.hypot(np.maximum(dx, 0.0), np.maximum(dy, 0.0))
    inside = np.minimum(np.maximum(dx, dy), 0.0)
    return outside + inside - r


def sd_frame(px, py, half, r, sw):
    return np.abs(sd_round_box(px, py, 256.0, 256.0, half, half, r)) - sw / 2.0


def sd_polygon(px, py, verts):
    d = (px - verts[0][0]) ** 2 + (py - verts[0][1]) ** 2
    s = np.ones_like(px)
    n = len(verts)
    for i in range(n):
        vx, vy = verts[i]
        wx, wy = verts[(i + 1) % n]
        ex, ey = wx - vx, wy - vy
        tx = np.clip(((px - vx) * ex + (py - vy) * ey) / (ex * ex + ey * ey), 0.0, 1.0)
        dx, dy = px - (vx + ex * tx), py - (vy + ey * tx)
        d = np.minimum(d, dx * dx + dy * dy)
        c1 = py >= vy
        c2 = py < wy
        c3 = ex * (py - vy) > ey * (px - vx)
        flip = (c1 & c2 & c3) | (~c1 & ~c2 & ~c3)
        s = np.where(flip, -s, s)
    return s * np.sqrt(d)


def sd_cog(px, py, r_out, r_root, r_in, teeth, tw, trx, start):
    cx = cy = 256.0
    ring = np.abs(np.hypot(px - cx, py - cy) - (r_root + r_in) / 2.0) - (r_root - r_in) / 2.0
    d = ring
    th = r_out - r_root + 12.0
    hh = th / 2.0
    cy_local = -(r_out + r_root - 12.0) / 2.0
    for k in range(teeth):
        ang = np.radians(start + k * 360.0 / teeth)
        c, s = np.cos(ang), np.sin(ang)
        rx = c * (px - cx) + s * (py - cy)
        ry = -s * (px - cx) + c * (py - cy)
        d = np.minimum(d, sd_round_box(rx, ry, 0.0, cy_local, tw / 2.0, hh, trx))
    return d


def render(design: str = DESIGN, color: str | None = COLOR, size: int = 512):
    """RGBA uint8 array `size`x`size` (drawn at that size, SDF anti-aliased)."""
    top, bottom, ink = palette_for(color)
    px, py, step = _grid(size)
    k = step  # coverage scale: 1 px in this render's units
    img = np.zeros((size, size, 4), dtype=np.float32)

    tile = sd_round_box(px, py, 256.0, 256.0, 256.0, 256.0, 116.0)
    tile_cov = np.clip(0.5 - tile / k, 0.0, 1.0)
    t = np.clip(py / 512.0, 0.0, 1.0)[..., None]
    bg = np.array(top, dtype=np.float32) * (1 - t) + np.array(bottom, dtype=np.float32) * t

    def over(rgb, cov):
        cov = np.clip(cov, 0.0, 1.0) * tile_cov
        rgb = np.asarray(rgb, dtype=np.float32)
        if rgb.ndim == 1:
            rgb = rgb.reshape(1, 1, 3)
        sa = cov[..., None]
        da = img[..., 3:4] / 255.0
        oa = sa + da * (1 - sa)
        numer = rgb * sa + img[..., :3] * da * (1 - sa)
        img[..., :3] = np.where(oa > 1e-6, numer / np.maximum(oa, 1e-6), 0.0)
        img[..., 3:4] = oa * 255.0

    over(bg, tile_cov)
    cover = lambda d: np.clip(0.5 - d / k, 0.0, 1.0)

    d = design.lower()
    if d == "r1":
        over(ink, cover(sd_frame(px, py, 172, 92, 34)))
        over(ink, cover(sd_cog(px, py, 124, 92, 44, 8, 48, 12, 22.5)))
    elif d == "r2":
        over(ink, 0.55 * cover(sd_frame(px, py, 166, 88, 34)))
        over(bg, cover(sd_frame(px, py, 172, 92, 62)))
        over(ink, cover(sd_frame(px, py, 172, 92, 34)))
        over(ink, cover(sd_cog(px, py, 106, 78, 38, 8, 40, 10, 22.5)))
    elif d == "r4":
        over(ink, cover(sd_frame(px, py, 152, 82, 32)))
        over(ink, cover(sd_cog(px, py, 112, 84, 44, 8, 44, 11, 22.5)))
        tri = sd_polygon(px, py, [(246, 232), (246, 280), (286, 256)]) - 6.0
        over(ink, cover(tri))
    elif d == "r5":
        over(ink, cover(sd_frame(px, py, 172, 92, 34)))
        cog = sd_cog(px, py, 118, 88, 42, 8, 46, 11, 22.5)
        cog_cov = cover(cog)
        over(ink, cog_cov)
        tint = np.array(top, dtype=np.float32) * 0.55 + np.array(ink, dtype=np.float32) * 0.45
        right = np.clip((px - 256.0) / k + 0.5, 0.0, 1.0)
        over(np.ones((size, size, 3), dtype=np.float32) * tint.reshape(1, 1, 3), cog_cov * right)
    else:
        raise SystemExit(f"unknown design {design}")
    return np.clip(img + 0.5, 0, 255).astype(np.uint8)


def png(design: str, color: str, size: int) -> Image.Image:
    return Image.fromarray(render(design, color, size), "RGBA")


# ---- SVG (mark and lockups) ----

def mark_svg_inner(top: str, bottom: str, ink: str, tint: str) -> tuple[str, str]:
    """(defs, body) for the r5 mark in a 160-unit box."""
    s = 160.0 / 512.0

    def f(v: float) -> str:
        return f"{v * s:.4f}".rstrip("0").rstrip(".")

    c = 80.0
    frame = (f'<rect x="{f(84)}" y="{f(84)}" width="{f(344)}" height="{f(344)}" rx="{f(92)}" '
             f'fill="none" stroke="{ink}" stroke-width="{f(34)}"/>')

    def cog(color: str) -> str:
        ring = (f'<circle cx="80" cy="80" r="{f((88 + 42) / 2)}" fill="none" stroke="{color}" '
                f'stroke-width="{f(88 - 42)}"/>')
        teeth = []
        th = (118 - 88 + 12) * s
        for k in range(8):
            ang = 22.5 + k * 45.0
            teeth.append(
                f'<rect x="{f(256 - 23)}" y="{f(256 - 118)}" width="{f(46)}" height="{f(118 - 88 + 12)}" '
                f'rx="{f(11)}" fill="{color}" transform="rotate({ang} 80 80)"/>')
        return ring + "".join(teeth)

    defs = (
        f'<linearGradient id="g" x1="0" y1="0" x2="0" y2="1">'
        f'<stop offset="0" stop-color="{top}"/><stop offset="1" stop-color="{bottom}"/></linearGradient>'
        f'<clipPath id="c"><rect width="160" height="160" rx="{f(116)}"/></clipPath>'
        f'<clipPath id="r"><rect x="80" y="0" width="80" height="160"/></clipPath>'
    )
    body = (
        f'<rect width="160" height="160" rx="{f(116)}" fill="url(#g)"/>'
        f'<g clip-path="url(#c)">{frame}{cog(ink)}'
        f'<g clip-path="url(#r)">{cog(tint)}</g></g>'
    )
    return defs, body


def hex_rgb_str(rgb) -> str:
    return "#{:02X}{:02X}{:02X}".format(*rgb)


def write_svgs():
    top, bottom, ink = palette_for(COLOR)
    tint = tuple(round(t * 0.55 + i * 0.45) for t, i in zip(top, ink))
    defs, body = mark_svg_inner(hex_rgb_str(top), hex_rgb_str(bottom), hex_rgb_str(ink), hex_rgb_str(tint))
    mark = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 160 160" width="160" height="160" '
            f'role="img" aria-label="RustyWallpaper mark"><defs>{defs}</defs>{body}</svg>\n')
    (LOGO / "rustywallpaper-mark.svg").write_text(mark, encoding="utf-8")

    src_dark = (LOGO / "rustywallpaper-lockup-for-dark.svg").read_text(encoding="utf-8")
    wordmark = src_dark[src_dark.index('<path fill='):]
    # Two paths carry the wordmark: the name and its second ink (both recoloured here).
    fills = re.findall(r'fill="#(?:[0-9A-Fa-f]{6}|fff)"', wordmark)
    variants = {
        "dark": ("#8BD3FF", "#FFFFFF"),
        "light": ("#2F7BD8", "#1A2636"),
    }
    assert len(fills) == 2, "the lockup wordmark carries two fills"
    for name, (word, other) in variants.items():
        order = iter([word, other])
        tail = re.sub(r'fill="#(?:[0-9A-Fa-f]{6}|fff)"',
                      lambda _m, order=order: f'fill="{next(order)}"', wordmark)
        svg = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 804 160" width="804" height="160" '
               f'role="img" aria-label="RustyWallpaper"><defs>{defs}</defs>{body}{tail}')
        (LOGO / f"rustywallpaper-lockup-for-{name}.svg").write_text(svg + "\n", encoding="utf-8")


def main():
    png_dir = LOGO / "png"
    png_dir.mkdir(parents=True, exist_ok=True)
    master = png(DESIGN, COLOR, 512)
    for size in (16, 24, 32, 64, 128, 256):
        master.resize((size, size), Image.Resampling.LANCZOS).save(png_dir / f"mark-{size}.png", optimize=True)
    master.save(png_dir / "mark-512.png", optimize=True)
    png(DESIGN, COLOR, 1024).save(png_dir / "mark-1024.png", optimize=True)
    for size in (16, 24, 32):
        master.resize((size, size), Image.Resampling.LANCZOS).save(
            png_dir / f"mark-small-{size}.png", optimize=True)
    master.resize((256, 256), Image.Resampling.LANCZOS).save(
        LOGO / "rustywallpaper.ico", format="ICO",
        sizes=[(s, s) for s in (16, 24, 32, 48, 64, 128, 256)])
    write_svgs()
    print("icons written to", LOGO)


if __name__ == "__main__":
    main()
