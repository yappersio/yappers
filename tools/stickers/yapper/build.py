"""Build the full 28-sticker Yappers pack. Usage: python build.py [name ...] [--dbg]"""
import json
import os
import sys

from PIL import Image, ImageChops, ImageDraw

import extra
import make_stickers as ms
from make_stickers import N, S, SIZE, Pen

OUT_DIR = os.path.dirname(os.path.abspath(__file__))

FRAMES = dict(ms.FRAMES)
FRAMES.update(extra.FRAMES)
EMOJI = dict(ms.EMOJI)
EMOJI.update(extra.EMOJI)
KEYS = {n: (k[1], k[2]) for n, k in ms.KEYS.items()}
KEYS.update(extra.KEYS)
NAMES = list(FRAMES)


PAD = 80
BOX = (-PAD, -PAD, SIZE + PAD, SIZE + PAD)


def render(name, i):
    """Draw on a padded canvas so zoom/rotation never loses off-screen content."""
    p = Pen(BOX)
    p.rot = 0.0
    p.rot_c = (160, 262)
    p.zoom = 1.0
    p.zoom_c = (160, 200)
    p.shift = (0, 0)
    p.over = Pen(BOX)
    FRAMES[name](p, i)
    img = p.img
    off = lambda v: (v + PAD) * S
    if abs(p.rot) > 0.01:
        img = img.rotate(-p.rot, center=(off(p.rot_c[0]), off(p.rot_c[1])), resample=Image.BICUBIC)
    if p.shift != (0, 0):
        img = ImageChops.offset(img, int(p.shift[0] * S), int(p.shift[1] * S))
    img.alpha_composite(p.over.img)
    z = p.zoom
    if abs(z - 1) > 1e-6:
        zx, zy = off(p.zoom_c[0]), off(p.zoom_c[1])
        img = img.transform(img.size, Image.AFFINE, (1 / z, 0, zx * (1 - 1 / z), 0, 1 / z, zy * (1 - 1 / z)),
                            resample=Image.BICUBIC)
    img = img.crop((PAD * S, PAD * S, (PAD + SIZE) * S, (PAD + SIZE) * S))
    return img.resize((SIZE, SIZE), Image.LANCZOS)


def make_preview(frames_by):
    cell, gap, pad, label_h, cols = 120, 6, 16, 24, 7
    gw = 2 * cell + gap
    gg = 24
    width = pad * 2 + cols * gw + (cols - 1) * gg
    rows = (len(NAMES) + cols - 1) // cols
    rh = label_h + cell + 14
    themes = [((244, 246, 248, 255), (30, 43, 56, 255)), ((27, 33, 41, 255), (235, 240, 245, 255))]
    sheet = Image.new("RGBA", (width, rh * rows * 2), (0, 0, 0, 255))
    d = ImageDraw.Draw(sheet)
    font = ms.load_font(17)
    for ti, (bg, fg) in enumerate(themes):
        for r in range(rows):
            y0 = (ti * rows + r) * rh
            d.rectangle([0, y0, width, y0 + rh], fill=bg)
            for c in range(cols):
                idx = r * cols + c
                if idx >= len(NAMES):
                    break
                name = NAMES[idx]
                x0 = pad + c * (gw + gg)
                d.text((x0, y0 + 3), name, font=font, fill=fg)
                for k, fi in enumerate(KEYS[name]):
                    th = frames_by[name][fi].resize((cell, cell), Image.LANCZOS)
                    sheet.alpha_composite(th, (x0 + k * (cell + gap), y0 + label_h))
    sheet.convert("RGB").save(os.path.join(OUT_DIR, "preview.png"))
    # actual size, all 28 at 120 px, light then dark
    cols = 7
    rows = (len(NAMES) + cols - 1) // cols
    W = cols * 126 + 12
    H = rows * 126 + 12
    out = Image.new("RGBA", (W, H * 2), (0, 0, 0, 255))
    for ti, (bg, fg) in enumerate(themes):
        ImageDraw.Draw(out).rectangle([0, ti * H, W, (ti + 1) * H], fill=bg)
        for idx, name in enumerate(NAMES):
            th = frames_by[name][KEYS[name][1]].resize((120, 120), Image.LANCZOS)
            out.alpha_composite(th, (6 + (idx % cols) * 126, ti * H + 6 + (idx // cols) * 126))
    out.convert("RGB").save(os.path.join(OUT_DIR, "actual-size.png"))


def preview_only():
    frames_by = {}
    for name in NAMES:
        im = Image.open(os.path.join(OUT_DIR, name + ".webp"))
        fr = []
        for i in range(im.n_frames):
            im.seek(i)
            f = im.convert("RGBA").copy()
            fr.extend([f] * max(1, round(im.info.get("duration", 66) / 66)))
        frames_by[name] = fr
    make_preview(frames_by)


def main():
    if "--preview" in sys.argv:
        return preview_only()
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    dbg = "--dbg" in sys.argv
    names = args or NAMES
    frames_by = {}
    for name in names:
        frames = [render(name, i) for i in range(N)]
        frames_by[name] = frames
        if not dbg:
            q = ms.save_webp(frames, os.path.join(OUT_DIR, name + ".webp"))
            print(name, q, os.path.getsize(os.path.join(OUT_DIR, name + ".webp")), flush=True)
    if dbg:
        idxs = list(range(0, N, 5))
        sheet = Image.new("RGBA", (len(idxs) * 320, 320 * len(names)), (244, 246, 248, 255))
        for r, name in enumerate(names):
            for k, idx in enumerate(idxs):
                sheet.alpha_composite(frames_by[name][idx], (k * 320, r * 320))
        sheet.convert("RGB").save(os.path.join(OUT_DIR, "_dbg.png"))
        return
    if not args:
        make_preview(frames_by)
        pack = {"id": "yappers-mascot", "name": "Yapper", "author": "Yappers", "license": "CC0-1.0",
                "stickers": [{"file": n + ".webp", "emoji": EMOJI[n]} for n in NAMES]}
        with open(os.path.join(OUT_DIR, "pack.json"), "w", encoding="utf-8") as f:
            f.write(json.dumps(pack, ensure_ascii=False, separators=(",", ":")))


if __name__ == "__main__":
    main()
