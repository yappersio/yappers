#!/usr/bin/env python
"""Yappers starling sticker pack: procedural die-cut animated stickers.
Run:  python make_bird.py            (all)   |  python make_bird.py hi love   (some)
Everything is drawn from geometric primitives at 4x and downscaled with LANCZOS."""
import math, random, json, os, sys
import numpy as np
import cv2
from PIL import Image, ImageDraw, ImageChops

HERE = os.path.dirname(os.path.abspath(__file__))
S = 4
W = 320
N = W * S
NF = 30
DUR = 66
G = 1.1                      # bird scale in design units -> canvas px
K = S * G
OX, OY = 160 * S, 168 * S    # bird origin on the supersampled canvas
BORDER = 10                  # white die-cut width (320px space)
OUT = (24, 16, 48, 255)
OW = 3.3                     # character outline width (320px space)


# ------------------------------------------------------------------ geometry
def bez(p0, p1, p2, p3, n=20):
    pts = []
    for i in range(n + 1):
        u = i / n
        a, b, c, d = (1 - u) ** 3, 3 * u * (1 - u) ** 2, 3 * u * u * (1 - u), u ** 3
        pts.append((a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0], a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1]))
    return pts


def rotp(pts, deg, cx=0, cy=0):
    c, s = math.cos(math.radians(deg)), math.sin(math.radians(deg))
    return [(cx + (x - cx) * c - (y - cy) * s, cy + (x - cx) * s + (y - cy) * c) for x, y in pts]


def ellpts(cx, cy, rx, ry, rot=0, n=72, a0=0, a1=360):
    pts = []
    for i in range(n + 1 if a1 - a0 < 360 else n):
        a = math.radians(a0 + (a1 - a0) * i / n)
        pts.append((rx * math.cos(a), ry * math.sin(a)))
    pts = rotp(pts, rot)
    return [(cx + x, cy + y) for x, y in pts]


def rr(cx, cy, w, h, r, rot=0, n=8):
    r = min(r, w / 2, h / 2)
    pts = []
    for ccx, ccy, a0 in [(w / 2 - r, -h / 2 + r, -90), (w / 2 - r, h / 2 - r, 0), (-w / 2 + r, h / 2 - r, 90), (-w / 2 + r, -h / 2 + r, 180)]:
        for i in range(n + 1):
            a = math.radians(a0 + 90 * i / n)
            pts.append((ccx + r * math.cos(a), ccy + r * math.sin(a)))
    pts = rotp(pts, rot)
    return [(cx + x, cy + y) for x, y in pts]


def rr4(cx, cy, w, h, a, b, c, d, n=8, rot=0):
    pts = []
    for ccx, ccy, r, a0 in [(w / 2 - b, -h / 2 + b, b, -90), (w / 2 - c, h / 2 - c, c, 0), (-w / 2 + d, h / 2 - d, d, 90), (-w / 2 + a, -h / 2 + a, a, 180)]:
        for i in range(n + 1):
            t = math.radians(a0 + 90 * i / n)
            pts.append((ccx + r * math.cos(t), ccy + r * math.sin(t)))
    pts = rotp(pts, rot)
    return [(cx + x, cy + y) for x, y in pts]


def star4(cx, cy, r, inner=0.3, rot=0):
    pts = []
    for i in range(8):
        a = math.radians(rot + i * 45 - 90)
        rad = r if i % 2 == 0 else r * inner
        pts.append((cx + rad * math.cos(a), cy + rad * math.sin(a)))
    return pts


def heart_pts(cx, cy, r, n=80):
    pts = []
    for i in range(n):
        a = 2 * math.pi * i / n
        x = 16 * math.sin(a) ** 3
        y = -(13 * math.cos(a) - 5 * math.cos(2 * a) - 2 * math.cos(3 * a) - math.cos(4 * a))
        pts.append((cx + x * r / 16.5, cy + y * r / 16.5 + r * 0.08))
    return pts


class P:
    """Painter: design units -> pixels (x*K+ox)."""
    def __init__(s, im, k, ox=0, oy=0):
        s.im, s.k, s.ox, s.oy = im, k, ox, oy
        s.d = ImageDraw.Draw(im)

    def T(s, pts):
        return [(s.ox + x * s.k, s.oy + y * s.k) for x, y in pts]

    def poly(s, pts, fill, out=None, ow=0):
        T = s.T(pts)
        if out is not None and ow > 0:
            s.d.polygon(T, fill=out)
            s.d.line(T + [T[0]], fill=out, width=max(1, int(2 * ow * s.k)), joint='curve')
        if fill is not None:
            s.d.polygon(T, fill=fill)

    def group(s, shapes, fill, out=OUT, ow=2.2):
        for pts in shapes:
            s.poly(pts, None, out, ow)
        for pts in shapes:
            s.poly(pts, fill)

    def ell(s, cx, cy, rx, ry, fill, out=None, ow=0, rot=0):
        s.poly(ellpts(cx, cy, rx, ry, rot), fill, out, ow)

    def line(s, pts, w, col):
        T = s.T(pts)
        s.d.line(T, fill=col, width=max(1, int(w * s.k)), joint='curve')
        r = w * s.k / 2
        for x, y in (T[0], T[-1]):
            s.d.ellipse([x - r, y - r, x + r, y + r], fill=col)

    def layer(s):
        return Image.new('RGBA', s.im.size, (0, 0, 0, 0))

    def blend(s, layer, alpha=1.0):
        if alpha < 1:
            a = layer.getchannel('A').point(lambda v: int(v * alpha))
            layer.putalpha(a)
        s.im.alpha_composite(layer)
        s.d = ImageDraw.Draw(s.im)


def mask_of(pts, k=K, ox=OX, oy=OY):
    m = Image.new('L', (N, N), 0)
    ImageDraw.Draw(m).polygon([(ox + x * k, oy + y * k) for x, y in pts], fill=255)
    return m


def vgrad(stops):
    ys = (np.arange(N) - OY) / K
    cols = [np.interp(ys, [a for a, _ in stops], [c[i] for _, c in stops]) for i in range(3)]
    arr = np.stack(cols, -1)[:, None, :].repeat(N, 1)
    return Image.fromarray(arr.astype(np.uint8), 'RGB')


# --------------------------------------------------------------- character base
def body_pts():
    pts = []
    for i in range(180):
        a = 2 * math.pi * i / 180
        c, s = math.cos(a), math.sin(a)
        bb, e = (86, 2.15) if s < 0 else (70, 2.5)
        yy = bb * math.copysign(abs(s) ** (2 / e), s)
        xx = 75 * math.copysign(abs(c) ** (2 / e), c) * (1 - 0.17 * max(0.0, -yy / 86) ** 1.4)
        pts.append((xx, yy))
    return pts


BODY = body_pts()
TUFT = [(20, -66), (27, -78), (31, -72), (38, -82), (41, -68), (47, -70), (45, -58), (32, -56)]
BELLY_TOP = []
_zz = random.Random(3)
for _i in range(14):
    _x = -68 + _i * (136 / 13)
    BELLY_TOP.append((_x, -8 + 0.004 * _x * _x - (8 if _i % 2 == 0 else -3) + _zz.uniform(-1.5, 1.5)))
BELLY = BELLY_TOP + [(72 * math.cos(math.radians(a)), 4 + 66 * math.sin(math.radians(a))) for a in range(10, 171, 5)]


def build_base():
    im = Image.new('RGBA', (N, N), (0, 0, 0, 0))
    p = P(im, K, OX, OY)
    # feet (under the body)
    for sx in (-1, 1):
        fx, fy = sx * 27, 69
        shapes = [ellpts(fx, fy, 10, 6), ellpts(fx - 9, fy + 9, 3.4, 5.8, 22 * sx), ellpts(fx, fy + 11, 3.4, 6), ellpts(fx + 9, fy + 9, 3.4, 5.8, -22 * sx)]
        p.group(shapes, (46, 54, 124, 255), OUT, 1.8)
    # tuft + body outline
    p.poly(TUFT, None, OUT, OW)
    p.poly(BODY, None, OUT, OW)
    mbody = mask_of(BODY)
    im.paste(vgrad([(-78, (26, 26, 62)), (-10, (28, 27, 64)), (30, (40, 34, 90)), (68, (86, 58, 140))]), mask=mbody)
    p.poly(TUFT, (22, 22, 52, 255))
    mfull = ImageChops.lighter(mbody, mask_of(TUFT))
    global BODYM
    BODYM = np.array(mfull).astype(np.float32) / 255.0
    # rim light
    mb = np.array(mbody)
    er = cv2.erode(mb, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (int(2.6 * K) | 1,) * 2))
    ring = (mb.astype(int) - er.astype(int)).clip(0, 255).astype(np.uint8)
    ys = (np.arange(N) - OY) / K
    wgt = np.clip(0.25 + (ys + 10) / 70, 0, 1)[:, None]
    ra = (ring * wgt * 0.9).astype(np.uint8)
    rl = Image.new('RGBA', (N, N), (126, 84, 176, 0))
    rl.putalpha(Image.fromarray(ra))
    im.alpha_composite(rl)
    # belly
    mbelly = mask_of(BELLY)
    ba = np.array(mbelly).astype(float) * np.clip(1 - (ys - 42) / 36, 0.0, 1)[:, None]
    ba = (ba * (np.array(mbody) / 255.0)).astype(np.uint8)
    bl = vgrad([(-20, (50, 112, 152)), (14, (54, 100, 152)), (40, (68, 84, 158)), (66, (92, 66, 152))]).convert('RGBA')
    bl.putalpha(Image.fromarray(ba))
    im.alpha_composite(bl)
    # belly top feather edge highlight
    el = Image.new('RGBA', (N, N), (0, 0, 0, 0))
    ep = P(el, K, OX, OY)
    ep.line(BELLY_TOP, 1.1, (98, 160, 200, 150))
    el.putalpha(ImageChops.multiply(el.getchannel('A'), mbody))
    im.alpha_composite(el)
    # galaxy
    gl = Image.new('RGBA', (N, N), (0, 0, 0, 0))
    gp = P(gl, K, OX, OY)
    rnd = random.Random(7)
    # soft blue/purple patches
    for cx, cy, rx, ry, rot, col in [(-18, -54, 30, 11, -12, (44, 54, 112, 170)), (4, -62, 12, 5, 0, (52, 66, 128, 150)),
                                      (50, 28, 11, 26, -20, (58, 70, 140, 80)), (-60, 14, 9, 26, 10, (80, 70, 150, 90)),
                                      (38, 61, 30, 8, -6, (150, 96, 178, 215)), (-34, 52, 16, 5, 8, (110, 76, 168, 150))]:
        gp.ell(cx, cy, rx, ry, col, rot=rot)
    n = 0
    while n < 80:
        x, y = rnd.uniform(-76, 76), rnd.uniform(-68, 66)
        if (x / 78) ** 2 + (y / 68) ** 2 > 0.92:
            continue
        if rnd.random() > 0.12 + 0.88 * max(0, (y - 10) / 56):
            continue
        r = rnd.choice([0.5, 0.6, 0.75, 0.9, 1.2])
        a = rnd.randint(150, 255)
        gp.ell(x, y, r, r, (255, 255, 255, a))
        n += 1
    for x, y, r, col in [(-24, 58, 4.2, (170, 150, 240, 230)), (-52, 34, 4.5, (160, 150, 230, 200)), (30, 36, 4, (170, 160, 240, 190)),
                         (56, 42, 3.6, (170, 150, 240, 180)), (-10, 26, 3.4, (150, 190, 240, 190)), (14, 62, 3.6, (180, 160, 250, 200)),
                         (-42, -52, 3.4, (110, 140, 220, 200)), (-60, -4, 3.2, (170, 150, 240, 190)), (44, 14, 3.4, (160, 170, 245, 170))]:
        gp.poly(star4(x, y, r, .32), col)
    for x, y, r in [(-60, 44, 6.2), (50, 50, 4.8), (44, -42, 5.4)]:
        gp.poly(star4(x, y, r, .28), (255, 188, 70, 255))
    # glossy highlights
    gp.ell(-47, -52, 8.5, 3.6, (255, 255, 255, 235), rot=-28)
    gp.ell(-35, -59, 2.2, 1.8, (255, 255, 255, 235))
    gp.ell(-40, 0, 3.6, 1.8, (255, 255, 255, 230), rot=-30)
    gp.ell(-36, 6, 1.2, 1.2, (255, 255, 255, 230))
    gp.ell(-68, 26, 1.8, 7, (255, 255, 255, 70), rot=8)
    gl.putalpha(ImageChops.multiply(gl.getchannel('A'), mfull))
    im.alpha_composite(gl)
    return im


# --------------------------------------------------------------- face parts
LAV = (190, 172, 255, 255)
BLUSH = (255, 112, 150)


def clip_fill(p, poly_pts, ellipse, color):
    m1 = mask_of(poly_pts, p.k, p.ox, p.oy)
    m2 = mask_of(ellpts(*ellipse), p.k, p.ox, p.oy)
    m = ImageChops.multiply(m1, m2)
    p.im.paste(Image.new('RGBA', p.im.size, color), mask=m)
    p.d = ImageDraw.Draw(p.im)


def eye(p, cx, cy, side, m='open', o=1.0, lx=0, ly=0, sc=1.0, **kw):
    rx, ry = 12.6 * sc, 15.6 * sc
    if m in ('open', 'angry', 'sad') and o < 0.14:
        m = 'arc_down'
    if m in ('open', 'angry', 'sad'):
        ry2 = ry * o
        p.ell(cx, cy, rx, ry2, (116, 94, 186, 255), OUT, 1.7)
        ix, iy = max(-3, min(3, lx)), max(-3, min(3, ly))
        p.ell(cx + ix - rx * .06, cy + iy - ry2 * .1, rx * .92, ry2 * .86, (38, 24, 84, 255))
        if kw.get('water'):
            p.ell(cx + ix, cy + iy + ry2 * 0.12, rx * .7, ry2 * .55, (52, 36, 110, 255))
            p.ell(cx + ix + 2, cy + ry2 * .62, rx * .62, ry2 * .2, (130, 205, 240, 255))
        hs = 1.25 if kw.get('water') else 1.0
        p.ell(cx - rx * .3 + ix, cy - ry2 * .36 + iy, 4.8 * sc * hs, 4.8 * sc * hs * min(1, o + .25), (255, 255, 255, 255))
        p.ell(cx + rx * .34 + ix, cy + ry2 * .34 + iy, 2.3 * sc, 2.3 * sc, (255, 255, 255, 255))
        if kw.get('spark'):
            p.poly(star4(cx + rx * .35, cy - ry2 * .3, 6, .3), (255, 255, 255, 255))
        if m == 'angry':
            ik, ok = 0.28, -0.10
            xi, xo = cx - side * rx, cx + side * rx   # side=-1 => left eye, inner x = +
            xo, xi = cx - side * rx, cx + side * rx
            # outer side = away from face centre
            xo, xi = (cx - rx, cx + rx) if side < 0 else (cx + rx, cx - rx)
            lid = [(xo - 4 * -side * 0 - 4 * (1 if side > 0 else -1) * -1, cy - ry - 6)]
            yo, yi = cy + ry2 * ok, cy + ry2 * ik
            ex = 4 * (1 if side > 0 else -1)
            lid = [(xo + ex, cy - ry - 6), (xi - ex, cy - ry - 6), (xi - ex, yi), (xo + ex, yo)]
            clip_fill(p, lid, (cx, cy, rx + 1.2, ry2 + 1.2), kw.get('lid', (27, 25, 60, 255)))
            p.line([(xo + ex * .3, yo), (xi - ex * .3, yi)], 2.2, OUT)
        if m == 'sad':
            xo, xi = (cx - rx, cx + rx) if side < 0 else (cx + rx, cx - rx)
            ex = 4 * (1 if side > 0 else -1)
            yo, yi = cy - ry2 * 0.0, cy - ry2 * 0.62
            lid = [(xo + ex, cy - ry - 6), (xi - ex, cy - ry - 6), (xi - ex, yi), (xo + ex, yo)]
            clip_fill(p, lid, (cx, cy, rx + 1.2, ry2 + 1.2), kw.get('lid', (27, 25, 60, 255)))
            p.line([(xo + ex * .3, yo), (xi - ex * .3, yi)], 2.2, OUT)
    elif m == 'arc_up':
        p.line(ellpts(cx, cy + 5 * sc, 13 * sc, 11 * sc, 0, 20, 200, 340), 4.6, LAV)
    elif m == 'arc_down':
        p.line(ellpts(cx, cy - 2 * sc, 13 * sc, 8 * sc, 0, 20, 25, 155), 4.6, LAV)
    elif m == 'heart':
        r = 17 * sc
        p.poly(heart_pts(cx, cy, r), (255, 92, 132, 255), (110, 20, 60, 255), 1.6)
        p.ell(cx - r * .36, cy - r * .3, r * .2, r * .13, (255, 255, 255, 255), rot=-35)
    elif m == 'squint':
        d = 1 if side < 0 else -1
        p.line([(cx - 11 * d, cy - 10), (cx + 9 * d, cy), (cx - 11 * d, cy + 10)], 4.8, LAV)
    elif m == 'wide':
        eye(p, cx, cy, side, 'open', 1.0, lx, ly, 1.14, **kw)


def rtrap(p, cx, ty, h, wt, wb, r, fill, outc):
    pts = [(cx - wt / 2 + r, ty + r), (cx + wt / 2 - r, ty + r), (cx + wb / 2 - r, ty + h - r), (cx - wb / 2 + r, ty + h - r)]
    p.poly(pts, None, outc, r + 1.5)
    p.poly(pts, fill, fill, r)


def beak(p, o=0.0, cx=0.0, cy=-6.0):
    BR = (112, 52, 22, 255)
    ORG = (255, 150, 32, 255)
    HI = (255, 218, 112, 255)
    if o < 0.3:
        p.poly(rr(cx, cy, 27, 21, 8, -6), ORG, BR, 1.6)
        p.poly(rr(cx - 5, cy - 4.5, 11, 5.5, 2.8, -10), HI)
        p.ell(cx - 9, cy - 5, 1.2, 1.2, (255, 255, 255, 255))
        return
    w = 27 + max(0, o - 1) * 6
    g = 3 + 12 * o
    ut = cy - 11 - g * .3
    hu, hl = 10, 8
    tot = hu + g + hl
    p.poly(rr(cx, ut + tot / 2, w, tot, min(9, tot / 2)), ORG, BR, 1.7)
    mcy = ut + hu + g / 2
    p.ell(cx, mcy, w * .36, g / 2 + 1.5, (112, 22, 50, 255), BR, 1.3)
    p.ell(cx, mcy + g * .22, w * .22, g * .2 + 1.2, (238, 100, 128, 255))
    p.poly(rr(cx - w * .18, ut + 3.6, w * .32, 3.4, 1.7), HI)
    p.ell(cx - w * .36, ut + 4, 1.1, 1.1, (255, 255, 255, 255))


def wing_pts(side, a, sc=0.88, parts=False):
    outline = bez((0, -14), (22, -14), (30, 12), (24, 34))
    outline += [(19, 31), (19, 46), (12, 41), (9, 53), (3, 45), (-1, 50)]
    outline += bez((-1, 50), (-9, 32), (-10, 6), (0, -14))[1:]
    th = math.radians(-a * side)
    c, s = math.cos(th), math.sin(th)

    def tw(pt):
        x, y = pt[0] * sc * side, pt[1] * sc
        return (66 * side + x * c - y * s, 0 + x * s + y * c)
    if parts:
        return tw
    return [tw(q) for q in outline]


def wing(p, side, a, alpha=1.0, thumb=False, sc=0.88):
    lay = p.layer() if alpha < 1 else None
    q = P(lay, p.k, p.ox, p.oy) if lay is not None else p
    q.poly(wing_pts(side, a, sc), (30, 32, 76, 255), OUT, 2.6)
    tw = wing_pts(side, a, sc, parts=True)
    tip = [tw(t) for t in [(24, 34), (19, 31), (19, 46), (12, 41), (9, 53), (3, 45), (-1, 50), (-6, 34), (4, 30), (14, 28)]]
    q.poly(tip, (62, 50, 118, 255))
    for a0, b0 in [((19, 31), (15, 16)), ((12, 41), (9, 22)), ((3, 45), (1, 24))]:
        q.line([tw(a0), tw(b0)], 1.3, (20, 18, 52, 255))
    q.ell(*tw((13, 2)), 2.6, 1.6, (255, 255, 255, 235), rot=-a * side + 20)
    if thumb:
        fx, fy = tw((8, 54))
        q.group([rr(fx, fy, 21, 17, 7), ellpts(fx - 3, fy - 13, 5, 8.5, 6)], (38, 40, 94, 255), OUT, 2.4)
        for d in (-4, 0, 4):
            q.line([(fx - 1, fy + d), (fx + 7, fy + d)], 1.5, (100, 88, 176, 255))
        q.ell(fx - 4, fy - 16, 1.6, 3, (255, 255, 255, 235), rot=6)
    if lay is not None:
        p.blend(lay, alpha)


# --------------------------------------------------------------- props
def heart(pc, cx, cy, r, fill=(255, 84, 128, 255), ow=2.2):
    if r < 0.5:
        return
    pc.poly(heart_pts(cx, cy, r), fill, OUT, ow)
    pc.ell(cx - r * .38, cy - r * .3, r * .2, r * .12, (255, 255, 255, 235), rot=-35)


def sparkle(pc, cx, cy, r, col=(255, 214, 80, 255), ow=1.5):
    if r < 0.6:
        return
    pc.poly(star4(cx, cy, r, .3), col, OUT, ow)


def note(pc, cx, cy, s, col):
    if s < 0.1:
        return
    head = ellpts(cx, cy, 5.2 * s, 4 * s, -22)
    stem = [(cx + 3.8 * s, cy - .8 * s), (cx + 6.6 * s, cy - .4 * s), (cx + 6.6 * s, cy - 17 * s), (cx + 3.8 * s, cy - 17 * s)]
    flag = bez((cx + 6.6 * s, cy - 17 * s), (cx + 8 * s, cy - 11 * s), (cx + 14 * s, cy - 11 * s), (cx + 12 * s, cy - 4 * s))
    flag += bez((cx + 12 * s, cy - 4 * s), (cx + 11 * s, cy - 8 * s), (cx + 8 * s, cy - 8.5 * s), (cx + 6.6 * s, cy - 9 * s))[1:]
    pc.group([head, stem, flag], col, OUT, 2.0)


def zee(pc, cx, cy, s, col=(170, 212, 255, 255)):
    if s < 0.3:
        return
    q = [(-1, -1), (1, -1), (1, -.5), (-.2, .5), (1, .5), (1, 1), (-1, 1), (-1, .5), (.2, -.5), (-1, -.5)]
    pc.poly([(cx + x * s, cy + y * s) for x, y in q], col, OUT, 2.0)


def drop(pc, cx, cy, r, fill=(120, 200, 255, 255), ow=1.6):
    if r < 0.4:
        return
    pts = [(cx, cy - 1.8 * r)]
    for i in range(0, 61):
        a = math.radians(326.25 + (573.75 - 326.25) * i / 60)
        pts.append((cx + r * math.cos(a), cy + r * math.sin(a)))
    pc.poly(pts, fill, OUT, ow)
    pc.ell(cx - r * .35, cy + r * .1, r * .22, r * .34, (255, 255, 255, 220), rot=15)


def cloud(pc, cx, cy, w, h, fill, ow=2.4):
    es = [(0, .15, .28, .45), (-.28, .22, .24, .38), (.3, .22, .24, .36), (-.08, -.08, .26, .5), (.16, -.02, .2, .42)]
    shapes = [ellpts(cx + a * w, cy + b * h, c * w, d * h) for a, b, c, d in es]
    shapes.append(rr(cx, cy + .3 * h, .9 * w, .42 * h, .18 * h))
    pc.group(shapes, fill, OUT, ow)


def puff(pc, cx, cy, r, fill=(244, 244, 255, 255)):
    if r < 1:
        return
    shapes = [ellpts(cx, cy, r, r * .9), ellpts(cx - r * .8, cy + r * .3, r * .62, r * .55), ellpts(cx + r * .8, cy + r * .3, r * .62, r * .55)]
    pc.group(shapes, fill, OUT, 1.8)


def anger(pc, cx, cy, r):
    if r < 1:
        return
    for k in range(4):
        c = k * 90 + 45
        pts = [(cx + r * math.cos(math.radians(a)), cy + r * math.sin(math.radians(a))) for a in range(c - 30, c + 31, 6)]
        pts += [(cx + r * .3 * math.cos(math.radians(a)), cy + r * .3 * math.sin(math.radians(a))) for a in range(c + 12, c - 13, -6)]
        pc.poly(pts, (232, 52, 52, 255), OUT, 1.8)


def bulb(pc, cx, cy, r, glow):
    if r < 1:
        return
    if glow > 0:
        for k in range(10):
            a = math.radians(k * 36 + 18)
            r0, r1 = r * 1.5, r * (1.5 + .6 * glow + .25 * ((k + int(glow * 7)) % 2))
            pc.line([(cx + r0 * math.cos(a), cy + r0 * math.sin(a)), (cx + r1 * math.cos(a), cy + r1 * math.sin(a))], 2.2, (255, 214, 60, 255))
    neck = rr(cx, cy + r * 1.15, r * 1.0, r * .62, 2)
    pc.group([ellpts(cx, cy, r, r), neck], (255, 226, 96, 255) if glow > 0 else (236, 236, 246, 255), OUT, 2.0)
    pc.poly(neck, (170, 176, 200, 255), OUT, 1.6)
    pc.line([(cx - r * .3, cy + r * .5), (cx - r * .15, cy), (cx, cy + r * .35), (cx + r * .15, cy), (cx + r * .3, cy + r * .5)], 1.2, (200, 120, 30, 255))
    pc.ell(cx - r * .45, cy - r * .4, r * .2, r * .13, (255, 255, 255, 240), rot=-40)


def feather(pc, cx, cy, rot, s=1.0):
    pc.group([ellpts(cx, cy, 11 * s, 4.2 * s, rot)], (34, 36, 86, 255), OUT, 2.0)
    pc.line(rotp([(cx - 8 * s, cy), (cx + 8 * s, cy)], rot, cx, cy), 1.2, (110, 96, 190, 255))


def laptop(p):
    shapes = [rr(0, 46, 106, 48, 7)]
    p.poly(shapes[0], (186, 192, 216, 255), OUT, 2.6)
    p.poly(rr(0, 72.5, 120, 7, 3), (122, 128, 156, 255), OUT, 2.2)
    p.poly(rr(0, 46, 98, 40, 5), (204, 210, 230, 255))
    p.poly(star4(0, 46, 9, .38), (255, 188, 70, 255), (150, 90, 20, 255), .8)
    p.ell(-36, 33, 8, 2.2, (255, 255, 255, 210), rot=-6)


# --------------------------------------------------------------- pose helpers
def sm(x):
    x = min(max(x, 0), 1)
    return x * x * (3 - 2 * x)


def pw(t, a, b):
    return sm((t - a) / (b - a))


def bump(t, a, b):
    if t <= a or t >= b:
        return 0.0
    return math.sin(math.pi * (t - a) / (b - a)) ** 2


def obk(x, s=1.9):
    x = min(max(x, 0), 1)
    x -= 1
    return x * x * ((s + 1) * x + s) + 1


def sinp(t, f, ph=0):
    return math.sin(2 * math.pi * (f * t + ph))


def hop(t, t0, t1, h, pre=.05, post=.08):
    if t0 <= t <= t1:
        p = (t - t0) / (t1 - t0)
        st = math.sin(math.pi * p)
        return -h * 4 * p * (1 - p), 1 - .06 * st, 1 + .10 * st
    if t0 - pre <= t < t0:
        q = (t - t0 + pre) / pre
        k = sm(q)
        return 0, 1 + .07 * k, 1 - .11 * k
    if t1 < t <= t1 + post:
        q = (t - t1) / post
        k = (1 - q) ** 1.6
        return 0, 1 + .08 * k, 1 - .13 * k
    return 0, 1, 1


def hops(t, lst):
    best = (0, 1, 1)
    for a, b, h in lst:
        r = hop(t, a, b, h)
        if r != (0, 1, 1):
            best = r
    return best


def E(m='open', **k):
    d = dict(m=m)
    d.update(k)
    return d


def pose(**k):
    d = dict(dx=0, dy=0, sx=1, sy=1, rot=0, el=E(), er=E(), beak=0, wl=6, wr=6, blush=0, tint=0, pre=None, post=None,
             front=None, back=None, pv=(0, 82), ghost=0, ringr=False, ringl=False)
    d.update(k)
    return d


def L(po, x, y):
    """bird-local design point -> canvas px (320 space) after the pose transform"""
    px, py = 160 + x * G, 168 + y * G
    cx, cy = 160 + po['pv'][0] * G, 168 + po['pv'][1] * G
    a = math.radians(po['rot'])
    vx, vy = (px - cx) * po['sx'], (py - cy) * po['sy']
    return (cx + vx * math.cos(a) - vy * math.sin(a) + po['dx'], cy + vx * math.sin(a) + vy * math.cos(a) + po['dy'])


def blinkv(t, c, w=.025):
    return 1 - .92 * bump(t, c - w, c + w)


# --------------------------------------------------------------- stickers
def s_hi(t):
    env = pw(t, .05, .17) * (1 - pw(t, .76, .86))
    dy, sx, sy = hops(t, [(0.0, .16, 11), (.20, .36, 11), (.80, .95, 22)])
    wr = 6 + env * (112 + 22 * sinp(t, 4.5, -.1))
    happy = t > .8
    el = E('arc_up') if happy else E('open', o=blinkv(t, .58))
    er = E('arc_up') if happy else E('open', o=blinkv(t, .58))

    def front(pc, po, t):
        k = bump(t, .8, .98)
        if k > 0:
            for (x, y, r, ph) in [(247, 104, 9, 0), (268, 132, 6, .3), (226, 80, 6, .6)]:
                sparkle(pc, x, y + po['dy'] * .3, r * (0.5 + .5 * math.sin(math.pi * min(1, k * 1.4 + ph * .2))) * k ** .3)
    return pose(dy=dy, sx=sx, sy=sy, wr=wr, wl=6 + env * 8 * sinp(t, 4.5), el=el, er=er, beak=.3 + .25 * env, rot=2 * sinp(t, 2), front=front,
                blush=.5 * bump(t, .78, 1.0) * 1.0 if t > .78 else 0)


def s_sing(t):
    sw = 5 * sinp(t, 1)
    big = t > .8
    o = (1.35 if big else .2 + .8 * (.5 + .5 * sinp(t, 6)))
    tt = 0 if not big else pw(t, .8, .86)
    dy = -2.5 * abs(sinp(t, 3))
    sy = 1 + .03 * sinp(t, 6) + (.05 * tt)
    cols = [(255, 214, 80, 255), (255, 128, 176, 255), (130, 196, 255, 255)]

    def front(pc, po, t):
        bx, by = L(po, 8, -6)
        for k in range(3):
            u = (t * 1 + k / 3) % 1
            sc = min(1, u * 5) * (1 - pw(u, .8, 1)) * 1.15
            x = bx + 46 + u * 30 + 8 * math.sin(u * 6.28 * 1.5 + k)
            y = by + 6 - u * 62
            note(pc, x, y, sc, cols[k])
        if big:
            k = obk((t - .8) / .08) * (1 - pw(t, .96, 1.0))
            note(pc, 238, 96, 1.9 * k, (255, 214, 80, 255))
            sparkle(pc, 262, 62, 7 * k)
            sparkle(pc, 214, 60, 5 * k)
    return pose(rot=sw - 3 * tt, dy=dy, sy=sy, beak=o, el=E('arc_up'), er=E('arc_up'), wl=16 + 10 * sinp(t, 3), wr=16 + 10 * sinp(t, 3, .5), front=front, blush=.3)


def s_yell(t):
    inh = bump(t, .05, .2)
    y = pw(t, .2, .3) * (1 - pw(t, .88, .97))
    shake = y
    dx = shake * (3.2 * sinp(t, 13) + 1.5 * sinp(t, 7, .2))
    dy = shake * 2.2 * sinp(t, 11, .1)
    sx = 1 + .08 * inh + .07 * y
    sy = 1 + .05 * inh - .01 * y
    o = 2.4 * y
    squint = y > .3
    el = E('squint') if squint else E('open', o=1 - .3 * inh)
    er = E('squint') if squint else E('open', o=1 - .3 * inh)

    def front(pc, po, t):
        if y < .3:
            return
        cx, cy = L(po, 0, -22)
        ph = int(t * 30) % 2
        for k in range(14):
            a = math.radians(-168 + k * (156 / 13) + (5 if ph else -2))
            if abs(k - 6.5) < 1.2:
                continue
            r0 = 94 + 3 * (k % 3) + 4 * ph
            r1 = r0 + 14 + 6 * ((k + ph) % 2)
            pc.line([(cx + r0 * math.cos(a), cy + r0 * math.sin(a)), (cx + r1 * math.cos(a), cy + r1 * math.sin(a))], 4.0, OUT)
            pc.line([(cx + r0 * math.cos(a), cy + r0 * math.sin(a)), (cx + r1 * math.cos(a), cy + r1 * math.sin(a))], 2.2, (255, 190, 50, 255))
    return pose(dx=dx, dy=dy, sx=sx, sy=sy, rot=-4 * y + 2 * shake * sinp(t, 9), beak=o, el=el, er=er, wl=6 + 30 * y, wr=6 + 30 * y, front=front, tint=.12 * y)


def s_love(t):
    pulse = 1 + .13 * sinp(t, 3)
    dy = -3.5 * abs(sinp(t, 2))
    hs = obk((t - .1) / .2) if t < .8 else 1 + .6 * pw(t, .8, .9)
    pop = t > .9

    def front(pc, po, t):
        if t < .9:
            hy = 84 - 14 * pw(t, .1, .9)
            r = 20 * hs * (1 + .06 * sinp(t, 4))
            heart(pc, 232, hy + 3 * sinp(t, 2), r)
        else:
            pass
        if t >= .8:
            u = (t - .8) / .2
            for k in range(6):
                a = math.radians(-180 + k * 36 + 10)
                d = 22 + 34 * u
                r = 7 * (1 - u * .6) * (1 if u < .9 else 0)
                if t < .9 and k % 2 == 0:
                    r *= pw(t, .88, .9)
                heart(pc, 232 + d * math.cos(a), 78 + d * math.sin(a) * .9, r, ow=1.6)
    return pose(dy=dy, sy=1 + .03 * sinp(t, 4), rot=4 * sinp(t, 1), el=E('heart', sc=pulse), er=E('heart', sc=pulse), blush=.85,
                wl=-38 + 6 * sinp(t, 2), wr=-38 + 6 * sinp(t, 2), beak=.2 + .15 * (.5 + .5 * sinp(t, 2)), front=front)


def s_think(t):
    chin = pw(t, .04, .14) * (1 - pw(t, .7, .76))
    aha = bump(t, .7, .8)
    dy, sx, sy = hop(t, .7, .79, 7)
    look = 1 - pw(t, .7, .73)
    eyeo = 1 + .12 * aha
    el = E('open', o=eyeo * blinkv(t, .45), lx=2.4 * look, ly=-2.8 * look)
    er = E('open', o=eyeo * blinkv(t, .45), lx=2.4 * look, ly=-2.8 * look)
    glow = pw(t, .7, .74)
    hide = 1 - pw(t, .94, 1.0)

    def front(pc, po, t):
        for i, (x, y, r, t0) in enumerate([(206, 108, 3.4, .08), (219, 94, 5.2, .18)]):
            s = obk((t - t0) / .08) * hide
            pc.group([ellpts(x, y, r * s, r * s)], (246, 246, 255, 255), OUT, 1.8) if s > .05 else None
        s = obk((t - .3) / .1) * hide
        if s > .05:
            cloud(pc, 236, 62, 76 * s, 48 * s, (246, 246, 255, 255))
            if t < .7:
                for k in range(3):
                    on = int(t * 30 / 3 + 0) % 4 > k - 1 if t > .36 else False
                    if on:
                        pc.ell(222 + k * 14, 62, 3.4 * s, 3.4 * s, (70, 60, 130, 255))
            else:
                bulb(pc, 236, 56, 13 * s * obk((t - .7) / .06), glow)
    return pose(dy=dy, sx=sx, sy=sy, rot=3 * sinp(t, 1) * (1 - aha), el=el, er=er, wr=6 + (-104 - 6) * chin, beak=.6 * aha, front=front,
                wl=6 - 14 * aha)


def s_sleep(t):
    br = sinp(t, 2)
    pop = bump(t, .8, .9)
    ro = 1 - .0
    awake = bump(t, .8, .92)
    dy = 2 + 1.5 * br - 2 * awake
    el = E('open', o=.95) if awake > .35 else E('arc_down')
    er = E('open', o=.95) if awake > .35 else E('arc_down')
    sx, sy = 1 - .02 * br, 1 + .04 * br
    if awake > .2:
        sy += .06 * awake
    zc = (170, 212, 255, 255)

    def front(pc, po, t):
        bx, by = L(po, 17, -5)
        if t < .78:
            r = 2 + 20 * pw(t, .02, .78) * (1 + .06 * br)
            cx, cy = bx + r * .55, by + r * .55
            lay = pc.layer()
            lp = P(lay, S)
            lp.ell(cx, cy, r, r, (214, 238, 255, 255), (96, 126, 196, 255), 1.7)
            pc.blend(lay, .72)
            pc.ell(cx - r * .38, cy - r * .38, r * .22, r * .14, (255, 255, 255, 255), rot=-40)
        elif t < .9:
            u = (t - .78) / .12
            cx, cy = bx + 12, by + 12
            for k in range(8):
                a = math.radians(k * 45 + 10)
                pc.ell(cx + (14 + 18 * u) * math.cos(a), cy + (14 + 18 * u) * math.sin(a), 2.8 * (1 - u * .7), 2.8 * (1 - u * .7), (214, 238, 255, 255), OUT, 1.3)
        for k in range(3):
            u = (t + k / 3) % 1
            sc = (5 + 5 * u) * min(1, u * 6) * (1 - pw(u, .78, 1))
            zee(pc, 214 + u * 28 + 5 * math.sin(u * 7 + k), 100 - u * 54, sc, zc)
    return pose(dy=dy, sx=sx, sy=sy, rot=3 * sinp(t, 1), el=el, er=er, beak=.08 + .08 * (.5 + .5 * br) + .5 * awake, front=front, wl=3, wr=3, blush=.2)


def s_type(t):
    f = 8
    a = -52 + 13 * sinp(t, f)
    b = -52 + 13 * sinp(t, f, .5)
    enter = bump(t, .84, .97)
    wl_, wr_ = a, b
    if enter > 0:
        k = obk((t - .84) / .08) * (1 - pw(t, .93, .98))
        wl_, wr_ = a * (1 - k) + 128 * k, b * (1 - k) + 128 * k
    look = 1 - enter
    el = E('arc_up') if enter > .4 else E('open', o=.82, ly=3.2 * look)
    er = E('arc_up') if enter > .4 else E('open', o=.82, ly=3.2 * look)

    def pre(p, po, t):
        laptop(p)

    def post(p, po, t):
        if enter < .1:
            for side, ang in ((-1, a if False else a), (1, b)):
                pass
    def front(pc, po, t):
        # key particles
        cols = [(255, 128, 176, 255), (130, 196, 255, 255), (255, 214, 80, 255), (150, 235, 170, 255)]
        for k in range(4):
            u = (t * 2 + k / 4) % 1
            x, y = L(po, (k - 1.5) * 22, 30)
            x += (k - 1.5) * 16 * u
            y -= 70 * u
            r = 3.4 * (1 - pw(u, .6, 1))
            if r > .3:
                pc.group([rr(x, y, r * 2, r * 2, r * .6, 20 * k)], cols[k], OUT, 1.3)
        sd = bump(t, .3, .72)
        if sd > 0:
            x, y = L(po, 62, -52)
            y += 36 * pw(t, .34, .7)
            drop(pc, x, y, 4.6 * min(1, sd * 3))
        if enter > .3:
            k = obk((t - .84) / .08)
            sparkle(pc, 240, 90, 8 * k * (1 - pw(t, .93, .98)))
            sparkle(pc, 84, 98, 6 * k * (1 - pw(t, .93, .98)))
    return pose(dy=1.2 * abs(sinp(t, f)) - 7 * enter, sy=1 + .04 * enter, rot=2 + 1.2 * sinp(t, 16, .1), dx=.7 * sinp(t, 12), el=el, er=er, wl=wl_, wr=wr_,
                beak=.05 + .3 * enter, pre=pre, front=front, ghost=1 if enter < .3 else 0, blush=0)


def s_laugh(t):
    f = 6
    fall = bump(t, .78, 1.0)
    rot = -9 - 6 * sinp(t, f) - 16 * (pw(t, .78, .88) * (1 - pw(t, .93, 1.0)))
    rot *= (1 if t < .78 else 1)
    # at loop ends rot must be 0 -> blend with envelope
    rot = rot * min(1, t / .06) * (1 - pw(t, .94, 1.0)) if True else rot
    sy = 1 + .05 * sinp(t, f, .25)
    dy = 3 * abs(sinp(t, f / 2)) * (1) + 9 * (pw(t, .78, .88) * (1 - pw(t, .93, 1.0)))
    o = .9 + .5 * sinp(t, f, .25)
    dy -= 0

    def front(pc, po, t):
        for side in (-1, 1):
            ex, ey = L(po, side * 38, -22)
            for k in range(3):
                u = (t * 3 + k / 3 + (.15 if side > 0 else 0)) % 1
                x = ex + side * (4 + 38 * u)
                y = ey + (-34 * u + 78 * u * u)
                r = 3.8 * (1 - pw(u, .7, 1))
                drop(pc, x, y, r)
    return pose(rot=rot, sy=sy, dy=dy, el=E('arc_up'), er=E('arc_up'), beak=o, wl=-58 + 9 * sinp(t, f), wr=-58 + 9 * sinp(t, f, .5), front=front, blush=.55,
                pv=(0, 82))


def s_sad(t):
    shud = bump(t, .84, .97)
    dx = 1.4 * sinp(t, 14) * shud
    cx, cy = 160, 50

    def back(pc, po, t):
        # rain between cloud and bird
        for k in range(8):
            u = (t * 2 + k * .137) % 1
            x = 120 + k * 11 + 3 * (k % 2)
            y0 = 64 + u * 38
            if y0 < 100:
                pc.line([(x, y0), (x - 1.5, min(y0 + 12, 106))], 2.2, (110, 160, 235, 255))

    def front(pc, po, t):
        cloud(pc, cx, cy, 108, 46, (150, 164, 200, 255))
        # drops below cloud
        for k in range(8):
            u = (t * 2 + k * .137) % 1
            x = 120 + k * 11 + 3 * (k % 2)
            y0 = 64 + u * 38
            if y0 < 100:
                pc.line([(x, y0), (x - 1.5, min(y0 + 12, 106))], 2.2, (110, 160, 235, 255))
        if .86 < t < .93:
            zg = [(0, 0), (-8, 12), (0, 12), (-9, 28)]
            pc.poly([(150 + x, 70 + y) for x, y in [(2, 0), (-8, 14), (-1, 14), (-9, 30), (8, 10), (1, 10), (6, 0)]], (255, 226, 80, 255), OUT, 1.6)
        # one tear
        u = (t * 1) % 1
        ex, ey = L(po, -37, -10)
        if u < .22:
            drop(pc, ex, ey, 4.6 * sm(u / .22) + .1)
        elif u < .9:
            v = (u - .22) / .68
            drop(pc, ex - 1 * v, ey + 62 * v * v * (3 - 2 * v) * .9 + 2, 4.6 * (1 - .4 * pw(v, .6, 1)))
    return pose(dx=dx, dy=5 + 1.5 * sinp(t, 1), sx=1.03, sy=.93 + .015 * sinp(t, 1), rot=-2 * sinp(t, 1), el=E('sad', o=1.1, water=True, lx=0, ly=2),
                er=E('sad', o=1.1, water=True, lx=0, ly=2), wl=-3, wr=-3, beak=0, back=None, front=front)


def s_angry(t):
    k = pw(t, .04, .4) * (1 - pw(t, .94, 1.0))
    sh = k * (.8 + .6 * bump(t, .82, .96))
    dx = 1.6 * sh * sinp(t, 12)
    pk = bump(t, .82, .97)

    def front(pc, po, t):
        for side in (-1, 1):
            x0, y0 = L(po, side * 58, -48)
            for j in range(3):
                u = (t * 2 + j / 3 + (.5 if side > 0 else 0)) % 1
                r = (6 + 12 * u) * min(1, u * 5) * (1 - pw(u, .75, 1)) * min(1, k * 3)
                puff(pc, x0 + side * (6 + u * 18), y0 - u * 50, r)
        if pk > 0:
            x, y = L(po, 56, -66)
            anger(pc, x, y, 15 * obk((t - .82) / .06) * (1 - pw(t, .94, .98)))
    return pose(dx=dx, sx=1 + .13 * k, sy=1 + .12 * k, tint=.62 * k, glow=.9 * k, el=E('angry', o=.9), er=E('angry', o=.9), beak=.0 if k < .5 else .16 * (.5 + .5 * sinp(t, 12)),
                wl=6 + 20 * k, wr=6 + 20 * k, front=front)


def s_bye(t):
    wav = pw(t, .02, .07) * (1 - pw(t, .1, .15))
    crouch = bump(t, .1, .2)
    up = pw(t, .2, .42) * (1 - pw(t, .72, .9))
    wsel = pw(t, .46, .52) * (1 - pw(t, .72, .78))
    dy = -48 * up + 3 * sinp(t, 4) * up
    land = bump(t, .88, 1.0)
    rise = bump(t, .2, .42)
    sy = 1 - .12 * crouch + .07 * rise - .12 * land
    sx = 1 + .08 * crouch - .05 * rise + .09 * land
    a = 44 + 40 * sinp(t, 7)
    wl = 6 + up * (a - 6)
    wr = 6 + up * (1 - wsel) * (a - 6) + wsel * (112 + 22 * sinp(t, 4.5)) + wav * (112 + 22 * sinp(t, 4.5))
    happy = t < .2 or wsel > .3 or t > .86
    el = E('arc_up') if happy else E('open')

    def front(pc, po, t):
        if .2 < t < .44:
            x, y = L(po, 0, 84)
            for k in range(3):
                xx = x + (k - 1) * 22
                v = (t * 8 + k * .3) % 1
                pc.line([(xx, y + 6 + 14 * v), (xx, y + 16 + 14 * v)], 2.8, OUT)
                pc.line([(xx, y + 6 + 14 * v), (xx, y + 16 + 14 * v)], 1.4, (255, 255, 255, 255))
        for k in range(4):
            u = (t - .3 - k * .07) / .5
            if 0 < u < 1:
                feather(pc, 112 + k * 30 + 12 * math.sin(u * 8 + k), 150 + u * 100, 30 * math.sin(u * 7 + k) + 90, .9)
        k = wsel * (1 - pw(t, .7, .74))
        if k > .3:
            x, y = L(po, 104, -30)
            sparkle(pc, x + 6, y - 6, 8 * (.5 + .5 * sinp(t, 4)))
    return pose(dy=dy, sx=sx, sy=sy, wr=wr, wl=wl, el=el, er=el, beak=.5 if (wsel > .3 or t < .2) else 0, front=front, rot=2 * sinp(t, 4) * wav)


def s_ok(t):
    up = obk((t - .08) / .14) * (1 - pw(t, .93, 1.0))
    wink = bump(t, .34, .5)
    wink2 = bump(t, .8, .93)
    w = max(wink, wink2)
    dy, sx, sy = hops(t, [(.5, .62, 6), (.78, .9, 9)])
    el = E('arc_up') if w > .5 else E('open', o=blinkv(t, .68))
    er = E('open', o=blinkv(t, .68), spark=(.5 < t < .75) or t > .88)

    def front(pc, po, t):
        sk = max(bump(t, .46, .62), bump(t, .84, .98))
        if sk > 0:
            x, y = L(po, 40, -42)
            sparkle(pc, x + 12, y - 10, 11 * sk ** .6)
            sparkle(pc, x + 28, y + 6, 6 * sk)
            sparkle(pc, x - 4, y - 28, 5 * sk)
    return pose(dy=dy - 2 * abs(sinp(t, 2)), sx=sx, sy=sy, rot=4 * sinp(t, 1), wr=6 + 80 * up, el=el, er=er, beak=.3 + .15 * w, blush=.45, front=front, ringr=True)


STICKERS = [
    ('hi', '\U0001F44B', s_hi, (6, 20)), ('singing', '\U0001F3A4', s_sing, (9, 26)), ('yelling', '\U0001F4E2', s_yell, (4, 17)),
    ('love', '\U0001F60D', s_love, (14, 27)), ('thinking', '\U0001F914', s_think, (14, 23)), ('sleeping', '\U0001F634', s_sleep, (13, 26)),
    ('typing', '⌨️', s_type, (7, 28)), ('laughing', '\U0001F602', s_laugh, (6, 24)), ('sad', '\U0001F622', s_sad, (8, 23)),
    ('angry', '\U0001F621', s_angry, (3, 15)), ('bye', '\U0001F44B', s_bye, (9, 18)), ('ok', '\U0001F44C', s_ok, (12, 27)),
]


# --------------------------------------------------------------- render
BASE = None
BODYM = None


def xform(layer, po):
    k = K / S * S  # layer lives in supersampled space; pivot in px
    cx, cy = OX + po['pv'][0] * K, OY + po['pv'][1] * K
    dx, dy = po['dx'] * S, po['dy'] * S
    a = math.radians(po['rot'])
    co, si = math.cos(a), math.sin(a)
    sx, sy = po['sx'], po['sy']
    m00, m01, m10, m11 = co / sx, si / sx, -si / sy, co / sy
    c0 = -m00 * (cx + dx) - m01 * (cy + dy) + cx
    f0 = -m10 * (cx + dx) - m11 * (cy + dy) + cy
    return layer.transform(layer.size, Image.AFFINE, (m00, m01, c0, m10, m11, f0), resample=Image.BICUBIC)


def screen_red(rgb, k):
    red = np.array([255, 48, 40], np.float32) * k
    return 255 - (255 - rgb) * (255 - red) / 255


def draw_bird(po, t):
    bl = BASE.copy()
    if po['tint'] > 0:
        arr = np.array(bl).astype(np.float32)
        sc_ = screen_red(arr[..., :3], po['tint'])
        m = BODYM[..., None]
        arr[..., :3] = arr[..., :3] * (1 - m) + sc_ * m
        bl = Image.fromarray(arr.clip(0, 255).astype(np.uint8), 'RGBA')
    p = P(bl, K, OX, OY)
    if po['blush'] > 0:
        lay = p.layer()
        lp = P(lay, K, OX, OY)
        for bx_ in (-46, 54):
            lp.ell(bx_, 0, 10, 6, BLUSH + (255,))
        p.blend(lay, min(1, po['blush']) * .55)
    lid = tuple(int(v) for v in screen_red(np.array([27, 25, 60], np.float32), po['tint'])) + (255,)
    for side, ed, ex_, ey_, es in ((-1, po['el'], -34, -31, 1.05), (1, po['er'], 44, -29, .9)):
        ed = dict(ed)
        m = ed.pop('m')
        ed['sc'] = ed.get('sc', 1.0) * es
        ed['lid'] = lid
        eye(p, ex_, ey_, side, m, **ed)
    beak(p, po['beak'], cx=6)
    if po['pre']:
        po['pre'](p, po, t)
    for side, a in ((-1, po['wl']), (1, po['wr'])):
        th = po['ringr'] and side > 0 and a > 50
        sc = .74 if th else (.95 if side < 0 else .82)
        if po['ghost']:
            for g, al in ((-16, .3), (16, .3)):
                wing(p, side, a + g, al, sc=sc)
        wing(p, side, a, thumb=th, sc=sc)
    if po['post']:
        po['post'](p, po, t)
    return xform(bl, po)


def die_cut(canvas):
    a = np.array(canvas)[..., 3]
    fg = (a > 110).astype(np.uint8)
    R = BORDER * S
    c = 7 * S
    d1 = cv2.distanceTransform(1 - fg, cv2.DIST_L2, 5)
    A = (d1 <= R + c).astype(np.uint8)
    d2 = cv2.distanceTransform(A, cv2.DIST_L2, 5)     # distance inside A to outside
    B = (d2 > c).astype(np.uint8) | fg
    d3 = cv2.distanceTransform(1 - fg, cv2.DIST_L2, 5)
    m = np.clip(R + .5 - d3, 0, 1) * B
    m = np.maximum(m, (a / 255.0))
    white = np.zeros((N, N, 4), np.uint8)
    white[..., :3] = 255
    white[..., 3] = (m * 255).astype(np.uint8)
    out = Image.fromarray(white, 'RGBA')
    out.alpha_composite(canvas)
    return out


def render(fn, i, raw=False):
    t = i / NF
    po = fn(t)
    canvas = Image.new('RGBA', (N, N), (0, 0, 0, 0))
    if po['back']:
        po['back'](P(canvas, S), po, t)
    canvas.alpha_composite(draw_bird(po, t))
    if po['front']:
        po['front'](P(canvas, S), po, t)
    out = die_cut(canvas)
    if po.get('glow', 0) > 0:
        a = np.array(out)[..., 3].astype(np.float32) / 255
        g = np.clip(cv2.GaussianBlur(a, (0, 0), 3.5 * S) * 1.9, 0, 1) * po['glow']
        gl = np.zeros((N, N, 4), np.uint8)
        gl[..., 0], gl[..., 1], gl[..., 2] = 255, 50, 50
        gl[..., 3] = (g * 255).astype(np.uint8)
        gi = Image.fromarray(gl, 'RGBA')
        gi.alpha_composite(out)
        out = gi
    if raw:
        return out
    return out.resize((W, W), Image.LANCZOS)


def save_webp(frames, path, maxkb=440):
    for q in (86, 80, 74, 68, 62, 56, 50, 44, 38, 32, 26):
        frames[0].save(path, save_all=True, append_images=frames[1:], duration=DUR, loop=0, quality=q, method=4, lossless=False)
        if os.path.getsize(path) <= maxkb * 1024:
            return q
    return q


def build(name):
    global BASE
    if BASE is None:
        BASE = build_base()
    for nm, em, fn, kf in STICKERS:
        if nm == name:
            frames = [render(fn, i) for i in range(NF)]
            q = save_webp(frames, os.path.join(HERE, nm + '.webp'))
            return nm, os.path.getsize(os.path.join(HERE, nm + '.webp')), q


def main():
    names = sys.argv[1:] or [s[0] for s in STICKERS]
    from multiprocessing import Pool
    with Pool(min(6, len(names))) as pool:
        for r in pool.imap_unordered(build, names):
            print(r, flush=True)
    pk = {"id": "yappers-starling", "name": "Yappers Starling", "author": "Yappers", "license": "CC0-1.0",
          "stickers": [{"file": nm + ".webp", "emoji": em} for nm, em, _, _ in STICKERS]}
    json.dump(pk, open(os.path.join(HERE, 'pack.json'), 'w', encoding='utf-8'), ensure_ascii=False, indent=2)


if __name__ == '__main__':
    main()
