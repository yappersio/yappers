# Renders the Threshold 1-bit bird (16/24/32) from yappers-logo.png: white body + orange beak as the mask,
# area downsample, 50% threshold, largest piece kept. Usage: python tools/threshold/pixel_bird_from_logo.py yappers-logo.png <outdir>
# then paste outdir/bird{16,24,32}.d into apps/desktop/src/shared/experiences/terminal/art/logo-1bit.svg.
import sys
from PIL import Image
src, out = sys.argv[1], sys.argv[2]
im = Image.open(src).convert("RGB")
W, H = im.size
mask = Image.new("L", (W, H))
px, mp = im.load(), mask.load()
for y in range(H):
    for x in range(W):
        r, g, b = px[x, y]
        mp[x, y] = 255 if r > 170 else 0   # white body + orange beak; blue bg/eye excluded
bb = mask.getbbox()
crop = mask.crop(bb)
cw, ch = crop.size
side = max(cw, ch)
sq = Image.new("L", (side, side))
sq.paste(crop, ((side - cw) // 2, (side - ch) // 2))
paths = {}
preview = Image.new("L", (32*8*3 + 40, 32*8), 40)
ox = 0
for n in (16, 24, 32):
    small = sq.resize((n, n), Image.BOX)
    sp = small.load()
    on = [[sp[x, y] >= 128 for x in range(n)] for y in range(n)]
    # keep only the largest 4-connected piece (drops a lone diagonal tail-tip pixel)
    seen = [[False]*n for _ in range(n)]; best = []
    for y0 in range(n):
        for x0 in range(n):
            if on[y0][x0] and not seen[y0][x0]:
                comp, st = [], [(x0, y0)]
                while st:
                    cx, cy = st.pop()
                    if 0 <= cx < n and 0 <= cy < n and on[cy][cx] and not seen[cy][cx]:
                        seen[cy][cx] = True; comp.append((cx, cy))
                        st += [(cx+1, cy), (cx-1, cy), (cx, cy+1), (cx, cy-1)]
                if len(comp) > len(best): best = comp
    keep = set(best)
    on = [[(x, y) in keep for x in range(n)] for y in range(n)]
    d = []
    for y in range(n):
        x = 0
        while x < n:
            if on[y][x]:
                s = x
                while x < n and on[y][x]:
                    x += 1
                d.append(f"M{s} {y}h{x-s}v1h-{x-s}z")
            else:
                x += 1
    paths[n] = "".join(d)
    cell = 256 // n
    for y in range(n):
        for x in range(n):
            if on[y][x]:
                for yy in range(cell):
                    for xx in range(cell):
                        preview.putpixel((ox + x*cell + xx, y*cell + yy), 255)
    ox += 256 + 20
preview.save(out + "/gen-preview.png")
for n, d in paths.items():
    open(f"{out}/bird{n}.d", "w").write(d)
print({n: len(d) for n, d in paths.items()})
