import os, sys
from PIL import Image, ImageDraw, ImageSequence
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import make_bird as mb
H = mb.HERE
def frames(nm):
    im = Image.open(os.path.join(H, nm + '.webp'))
    return [f.convert('RGBA') for f in ImageSequence.Iterator(im)]
def over(bg, fr, pos):
    bg.paste(fr, pos, fr)
LIGHT, DARK = (238, 240, 248), (24, 26, 36)
# preview: 4x3 cells, each 2 frames x (light,dark)
cell = 320
pv = Image.new('RGB', (4 * 2 * cell, 3 * 2 * cell), LIGHT)
for k, (nm, em, fn, kf) in enumerate(mb.STICKERS):
    fr = frames(nm)
    cx, cy = (k % 4) * 2 * cell, (k // 4) * 2 * cell
    for j, fi in enumerate(kf):
        for r, col in enumerate((LIGHT, DARK)):
            ImageDraw.Draw(pv).rectangle([cx + j * cell, cy + r * cell, cx + j * cell + cell - 1, cy + r * cell + cell - 1], fill=col)
            over(pv, fr[fi], (cx + j * cell, cy + r * cell))
pv.save(os.path.join(H, 'preview.png'))
# actual size 120
a = Image.new('RGB', (6 * 120, 4 * 120), LIGHT)
for k, (nm, em, fn, kf) in enumerate(mb.STICKERS):
    f = frames(nm)[kf[1]].resize((120, 120), Image.LANCZOS)
    for r, col in enumerate((LIGHT, DARK)):
        x, y = (k % 6) * 120, ((k // 6) * 2 + r) * 120
        ImageDraw.Draw(a).rectangle([x, y, x + 119, y + 119], fill=col)
        over(a, f, (x, y))
a.save(os.path.join(H, 'actual-size.png'))
# closeups from supersampled render of a calm frame (hi f0 face) and a raised wing (hi f8)
mb.BASE = mb.build_base()
hi = [s for s in mb.STICKERS if s[0] == 'hi'][0][2]
ok = [s for s in mb.STICKERS if s[0] == 'ok'][0][2]
yl = [s for s in mb.STICKERS if s[0] == 'yelling'][0][2]
c = Image.new('RGB', (1280, 960), LIGHT)
def crop(fn, i, box, size):
    im = mb.render(fn, i, raw=True).crop(box).resize(size, Image.LANCZOS)
    return im
b1 = crop(hi, 0, (200, 340, 1080, 880), (640, 392))          # face/beak 2x (of 320 space)
b2 = crop(yl, 16, (200, 340, 1080, 880), (640, 392))
b3 = crop(ok, 14, (700, 360, 1240, 900), (440, 440))
b4 = crop(hi, 8, (700, 240, 1240, 780), (440, 440))
for im, pos in ((b1, (0, 0)), (b2, (640, 0)), (b3, (0, 440)), (b4, (440, 440))):
    c.paste(im, pos, im)
c.save(os.path.join(H, 'closeups.png'))
