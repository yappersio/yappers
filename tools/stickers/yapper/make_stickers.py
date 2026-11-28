"""Yappers mascot stickers, v2 detail pass (8 stickers).

Procedural Pillow drawing at 4x supersampling, downsampled with LANCZOS.
Writes animated WebP stickers, preview.png and pack.json next to this file.

Run: python make_stickers.py [name ...]   (no args = all)
"""
import json
import math
import os
import sys

from PIL import Image, ImageChops, ImageDraw, ImageFont

OUT_DIR = os.path.dirname(os.path.abspath(__file__))

S = 4
SIZE = 320
N = 30
FRAME_MS = 66           # 30 * 66 = 1.98 s, ~15 fps
MAX_BYTES = 450 * 1000
OW = 5.0                # outline width, everywhere (body, hands, props)
OWE = 3.0               # eye ring
BOTTOM = 266            # feet bottom

BODY = (79, 191, 168, 255)
HILITE = (150, 226, 211, 255)
OUT = (30, 43, 56, 255)
WHITE = (255, 255, 255, 255)
CHEEK = (255, 143, 163, 255)
CHEEK_DEEP = (255, 84, 116, 255)
TONGUE = (255, 122, 146, 255)
HEART = (255, 96, 140, 255)
BUBBLE = (255, 209, 102, 255)
TEAR = (124, 200, 255, 255)
TEAR_HI = (200, 234, 255, 255)
BAG = (46, 128, 116, 255)
CONE = (232, 170, 92, 255)
CONE_D = (186, 120, 56, 255)
SCOOP_PINK = (255, 150, 190, 255)
SCOOP_CREAM = (255, 245, 222, 255)
CHERRY = (232, 40, 70, 255)
MUG = (255, 138, 128, 255)
MUG_HI = (255, 196, 188, 255)
COFFEE = (112, 66, 40, 255)
STEAM = (238, 244, 250, 255)
SOFT = (222, 236, 250, 150)
SPARK = (255, 236, 120, 255)

TAU = 2 * math.pi
RX, RY = 95, 88


# ------------------------------------------------------------ math helpers

def clamp01(x):
    return max(0.0, min(1.0, x))


def ease(x):
    x = clamp01(x)
    return x * x * (3 - 2 * x)


def backout(x):
    x = clamp01(x)
    return 1 + 2.7 * (x - 1) ** 3 + 1.7 * (x - 1) ** 2


def kf(t, pts):
    """Eased keyframe interpolation. pts = [(t, v), ...] sorted."""
    if t <= pts[0][0]:
        return pts[0][1]
    for (t0, v0), (t1, v1) in zip(pts, pts[1:]):
        if t <= t1:
            if t1 == t0:
                return v1
            return v0 + (v1 - v0) * ease((t - t0) / (t1 - t0))
    return pts[-1][1]


def bump(t, a, b):
    if t <= a or t >= b:
        return 0.0
    return math.sin(math.pi * (t - a) / (b - a))


def lerp(a, b, k):
    return a + (b - a) * k


# ------------------------------------------------------------ geometry

def ellipse_pts(cx, cy, rx, ry, n=64):
    return [(cx + rx * math.cos(TAU * k / n), cy + ry * math.sin(TAU * k / n)) for k in range(n)]


def capsule_pts(x1, y1, x2, y2, r, n=28):
    th = math.atan2(y2 - y1, x2 - x1)
    pts = []
    for k in range(n + 1):
        a = th - math.pi / 2 + math.pi * k / n
        pts.append((x2 + r * math.cos(a), y2 + r * math.sin(a)))
    for k in range(n + 1):
        a = th + math.pi / 2 + math.pi * k / n
        pts.append((x1 + r * math.cos(a), y1 + r * math.sin(a)))
    return pts


def rrect_pts(cx, cy, w, h, r, n=8):
    r = min(r, w / 2, h / 2)
    pts = []
    corners = [(cx + w / 2 - r, cy + h / 2 - r, 0), (cx - w / 2 + r, cy + h / 2 - r, 90),
               (cx - w / 2 + r, cy - h / 2 + r, 180), (cx + w / 2 - r, cy - h / 2 + r, 270)]
    for ox, oy, a0 in corners:
        for k in range(n + 1):
            a = math.radians(a0 + 90 * k / n)
            pts.append((ox + r * math.cos(a), oy + r * math.sin(a)))
    return pts


def xf(pts, ox, oy, ang=0.0, sc=1.0, flip=1):
    a = math.radians(ang)
    c, s = math.cos(a), math.sin(a)
    out = []
    for x, y in pts:
        x *= flip * sc
        y *= sc
        out.append((ox + x * c - y * s, oy + x * s + y * c))
    return out


def heart_pts(cx, cy, s, n=48):
    pts = []
    for k in range(n):
        t = TAU * k / n
        x = 16 * math.sin(t) ** 3
        y = -(13 * math.cos(t) - 5 * math.cos(2 * t) - 2 * math.cos(3 * t) - math.cos(4 * t))
        pts.append((cx + x * s / 16, cy + y * s / 16))
    return pts


def star_pts(cx, cy, R, r, ang=0.0):
    pts = []
    for k in range(8):
        a = math.radians(ang + 45 * k - 90)
        rr = R if k % 2 == 0 else r
        pts.append((cx + rr * math.cos(a), cy + rr * math.sin(a)))
    return pts


def drop_pts(x, y, r, h):
    """Teardrop: circle (x,y,r) with tip at (x, y-h)."""
    if h <= r:
        h = r * 1.01
    beta = math.acos(r / h)
    pts = [(x, y - h)]
    n = 20
    for k in range(n + 1):
        th = beta + (TAU - 2 * beta) * k / n
        pts.append((x + r * math.sin(th), y - r * math.cos(th)))
    return pts


def bow(cx, cy, r, h, sign=1, n=24, tilt=0.0):
    """Arc polyline; sign=+1 smile-shaped (middle low), -1 arch."""
    pts = []
    for k in range(n + 1):
        u = -1 + 2 * k / n
        pts.append((cx + r * u, cy + sign * h * (1 - u * u) + tilt * u))
    return pts


IDT = lambda pts: pts


def P_rr(T, cx, cy, w, h, r):
    return lambda g: T(rrect_pts(cx, cy, w + 2 * g, h + 2 * g, r + g, 20))


def P_cap(T, x1, y1, x2, y2, r):
    return lambda g: T(capsule_pts(x1, y1, x2, y2, r + g, 28))


def P_el(T, cx, cy, rx, ry):
    return lambda g: T(ellipse_pts(cx, cy, rx + g, ry + g, 96))


# ------------------------------------------------------------ pen

class Pen:
    def __init__(self, box=(0, 0, SIZE, SIZE)):
        self.box = box
        self.ox, self.oy = box[0], box[1]
        self.img = Image.new("RGBA", (int((box[2] - box[0]) * S), int((box[3] - box[1]) * S)), (0, 0, 0, 0))
        self.d = ImageDraw.Draw(self.img)

    def pt(self, x, y):
        return ((x - self.ox) * S, (y - self.oy) * S)

    def ell(self, cx, cy, rx, ry, fill):
        if rx <= 0 or ry <= 0:
            return
        a = self.pt(cx - rx, cy - ry)
        b = self.pt(cx + rx, cy + ry)
        self.d.ellipse([a, b], fill=fill)

    def oell(self, cx, cy, rx, ry, fill, ow=OW):
        if ow > 0:
            self.ell(cx, cy, rx + ow, ry + ow, OUT)
        self.ell(cx, cy, rx, ry, fill)

    def poly(self, pts, fill):
        self.d.polygon([self.pt(x, y) for x, y in pts], fill=fill)

    def line(self, pts, w, fill):
        self.d.line([self.pt(x, y) for x, y in pts], fill=fill, width=int(round(w * S)), joint="curve")

    def stroke(self, pts, w, fill=OUT):
        self.line(pts, w, fill)
        r = w / 2
        self.ell(pts[0][0], pts[0][1], r, r, fill)
        self.ell(pts[-1][0], pts[-1][1], r, r, fill)

    def cap(self, x1, y1, x2, y2, r, fill, ow=OW):
        if ow > 0:
            self.poly(capsule_pts(x1, y1, x2, y2, r + ow, 28), OUT)
        self.poly(capsule_pts(x1, y1, x2, y2, r, 28), fill)

    def group2(self, shapes, fill, ow=OW):
        """Union of parametric shapes (callables grow -> pts), exact offset outline."""
        for sh in shapes:
            self.poly(sh(ow), OUT)
        for sh in shapes:
            self.poly(sh(0), fill)

    def group(self, shapes, fill, ow=OW):
        """Union of shapes with one merged outline, then fill."""
        for pts in shapes:
            self.poly(pts, OUT)
            self.line(pts + [pts[0]], 2 * ow, OUT)
        for pts in shapes:
            self.poly(pts, fill)

    def clip(self, mask_pts, fn):
        xs = [x for x, _ in mask_pts]
        ys = [y for _, y in mask_pts]
        bx0 = max(self.box[0], int(math.floor(min(xs))) - 1)
        by0 = max(self.box[1], int(math.floor(min(ys))) - 1)
        bx1 = min(self.box[2], int(math.ceil(max(xs))) + 1)
        by1 = min(self.box[3], int(math.ceil(max(ys))) + 1)
        if bx1 <= bx0 or by1 <= by0:
            return
        q = Pen((bx0, by0, bx1, by1))
        fn(q)
        m = Image.new("L", q.img.size, 0)
        ImageDraw.Draw(m).polygon([q.pt(x, y) for x, y in mask_pts], fill=255)
        q.img.putalpha(ImageChops.multiply(q.img.getchannel("A"), m))
        self.img.alpha_composite(q.img, (int(round((bx0 - self.ox) * S)), int(round((by0 - self.oy) * S))))


# ------------------------------------------------------------ face parts

def eye(p, ex, ey, lx=0.0, ly=0.0, lid=0.0, lid_low=0.0, rx=22, ry=27, pr=1.0,
        tilt=0.0, water=0.0, shine=True):
    p.ell(ex, ey, rx + OWE, ry + OWE, OUT)
    pts = ellipse_pts(ex, ey, rx, ry)

    def fn(q):
        q.ell(ex, ey, rx, ry, WHITE)
        if water > 0:
            yw = ey + ry - 2 * ry * water
            q.poly([(ex - rx - 2, yw), (ex + rx + 2, yw), (ex + rx + 2, ey + ry + 3), (ex - rx - 2, ey + ry + 3)], TEAR)
            q.line([(ex - rx - 2, yw), (ex + rx + 2, yw)], 2.0, TEAR_HI)
        q.ell(ex + lx, ey + ly, 12 * pr, 13 * pr, OUT)
        if shine:
            q.ell(ex + lx + 5 * pr, ey + ly - 6 * pr, 4.6 * pr, 4.6 * pr, WHITE)
            q.ell(ex + lx - 5 * pr, ey + ly + 6 * pr, 2.3 * pr, 2.3 * pr, WHITE)
        if lid > 0:
            yl = ey - ry + 2 * ry * lid
            q.poly([(ex - rx - 5, ey - ry - 5), (ex + rx + 5, ey - ry - 5),
                    (ex + rx + 5, yl + tilt), (ex - rx - 5, yl - tilt)], BODY)
            q.stroke([(ex - rx - 3, yl - tilt), (ex + rx + 3, yl + tilt)], 5, OUT)
        if lid_low > 0:
            yl = ey + ry - 2 * ry * lid_low
            q.poly([(ex - rx - 5, ey + ry + 5), (ex + rx + 5, ey + ry + 5),
                    (ex + rx + 5, yl), (ex - rx - 5, yl)], BODY)
            q.stroke([(ex - rx - 3, yl), (ex + rx + 3, yl)], 5, OUT)

    p.clip(pts, fn)


def eye_arc(p, ex, ey, r=18, h=12, sign=-1, w=8, tilt=0.0):
    """Closed eye: sign -1 = happy arch, +1 = sleepy bowl."""
    p.stroke(bow(ex, ey, r, h, sign, tilt=tilt), w, OUT)


def eye_chevron(p, ex, ey, side, s=14, w=7):
    """> < crying squint. side=+1 right eye (points left <)... """
    k = -side
    p.stroke([(ex + k * -s, ey - s), (ex + k * s, ey), (ex + k * -s, ey + s)], w, OUT)


def eye_heart(p, ex, ey, s):
    if s < 1:
        return
    p.group([heart_pts(ex, ey - 1, s)], HEART, ow=3.2)
    p.ell(ex - s * 0.42, ey - s * 0.45, s * 0.16, s * 0.12, WHITE)


def brow(p, x, y, L=16, ang=0.0, h=0.0, w=6.5):
    a = math.radians(ang)
    c, s = math.cos(a), math.sin(a)
    pts = []
    for k in range(13):
        u = -1 + 2 * k / 12
        lx, ly = L * u, -h * (1 - u * u)
        pts.append((x + lx * c - ly * s, y + lx * s + ly * c))
    p.stroke(pts, w, OUT)


def mouth(p, cx, cy, w, h, top=0.0, tongue=0.6, teeth=0.0):
    """Open D-shaped mouth. top>0 sags the upper edge (smile), top<0 arches it."""
    pts = [(cx + w * (-1 + 2 * k / 16), cy + top * (1 - (-1 + 2 * k / 16) ** 2)) for k in range(17)]
    for k in range(1, 20):
        a = math.pi * k / 20
        pts.append((cx + w * math.cos(a), cy + h * math.sin(a)))
    p.poly(pts, OUT)
    if tongue > 0 or teeth > 0:
        def fn(q):
            if teeth > 0:
                q.poly([(cx - w - 2, cy - 12 + min(0, top)), (cx + w + 2, cy - 12 + min(0, top)),
                        (cx + w + 2, cy + teeth + top * 0.4), (cx - w - 2, cy + teeth + top * 0.4)], WHITE)
            if tongue > 0:
                q.ell(cx, cy + h * 0.95, w * 0.62, h * 0.55 * tongue + 2, TONGUE)
        p.clip(pts, fn)


def smile(p, cx, cy, r=26, h=14, w=7, tilt=0.0):
    p.stroke(bow(cx, cy, r, h, 1, tilt=tilt), w, OUT)


def frown(p, cx, cy, r=22, h=10, w=7, tilt=0.0):
    p.stroke(bow(cx, cy, r, h, -1, tilt=tilt), w, OUT)


def tear(p, x, y, r=8, h=None):
    h = h or r * 2.3
    p.group([drop_pts(x, y, r, h)], TEAR, ow=3.0)
    p.ell(x - r * 0.35, y - r * 0.1, r * 0.28, r * 0.4, TEAR_HI)


def sweat(p, x, y, r=7):
    tear(p, x, y, r)


def sparkle(p, x, y, R, ang=0.0):
    if R < 1:
        return
    p.group([star_pts(x, y, R, R * 0.28, ang)], SPARK, ow=2.6)


def zed(p, x, y, s, w=5):
    pts = [(x - s, y - s), (x + s, y - s), (x - s, y + s), (x + s, y + s)]
    p.stroke(pts, w + 5, OUT)
    p.stroke(pts, w, STEAM)


# ------------------------------------------------------------ body parts

def pose(sq=0.0, hop=0.0, rx0=RX, ry0=RY):
    ry = ry0 * (1 + sq)
    rx = rx0 * (1 - 0.8 * sq)
    cy = BOTTOM - ry - 8 - hop
    return rx, ry, cy


def antenna(p, cx, cy, ry, bx, by, dots=(0, 0, 0), sc=1.0, rx=RX):
    p.cap(cx + 30, cy - ry + 12, bx, by + 16 * sc, 6, BODY)
    p.oell(bx, by, 27 * sc, 23 * sc, BUBBLE)
    p.ell(bx - 12 * sc, by - 7 * sc, 7 * sc, 3.5 * sc, (255, 236, 180, 255))
    for k, dx in enumerate((-10, 0, 10)):
        p.ell(bx + dx * sc, by + dots[k], 4.5 * sc, 4.5 * sc, OUT)


def feet(p, cx, cy, rx, ry, spread=36):
    fy = cy + ry - 6
    p.oell(cx - spread, fy, 24, 14, BODY)
    p.oell(cx + spread, fy, 24, 14, BODY)


def body(p, cx, cy, rx=RX, ry=RY, cheek=CHEEK, cheek_s=1.0):
    p.oell(cx, cy, rx, ry, BODY)
    p.ell(cx - rx * 0.59, cy - ry * 0.66, 16, 9, HILITE)
    p.ell(cx - rx * 0.31, cy - ry * 0.8, 5, 3, HILITE)
    p.ell(cx - rx * 0.65, cy + 22, 14 * cheek_s, 9.5 * cheek_s, cheek)
    p.ell(cx + rx * 0.65, cy + 22, 14 * cheek_s, 9.5 * cheek_s, cheek)


def arm_angle(sx, sy, wx, wy):
    return math.degrees(math.atan2(wx - sx, -(wy - sy)))


def arm_mitt(p, sx, sy, wx, wy, flip=1, sc=1.0):
    """Arm with a clean round mitten and a thumb nub."""
    ang = arm_angle(sx, sy, wx, wy)
    T = lambda pts: xf(pts, wx, wy, ang, sc, flip)
    p.group2([P_cap(IDT, sx, sy, wx, wy, 12), P_el(T, 0, -5, 17, 17), P_cap(T, -11, -5, -21, -15, 7.5)], BODY)
    p.poly(T(ellipse_pts(5, -10, 5, 3.5, 24)), HILITE)


def arm_wave(p, sx, sy, wx, wy, flip=1, sc=1.0, extra=0.0):
    """Arm with an open mitten hand: palm, 4 rounded fingers, clear thumb."""
    ang = arm_angle(sx, sy, wx, wy) + extra
    T = lambda pts: xf(pts, wx, wy, ang, sc, flip)
    shapes = [P_cap(IDT, sx, sy, wx, wy, 12), P_el(T, 0, -16, 25, 23)]
    for bx, fa in ((-15, -22), (-5, -8), (5, 8), (15, 22)):
        a = math.radians(fa)
        tip = (bx + 27 * math.sin(a), -32 - 27 * math.cos(a))
        shapes.append(P_cap(T, bx, -32, tip[0], tip[1], 7.4))
    shapes.append(P_cap(T, -19, -10, -37, -24, 8.5))
    p.group2(shapes, BODY)
    for bx in (-10, 0, 10):
        p.stroke(T([(bx, -35), (bx, -45)]), 3.2, OUT)
    p.poly(T(ellipse_pts(-6, -17, 8, 5, 24)), HILITE)


def arm_thumbs_up(p, sx, sy, fx, fy, sc=1.0):
    """Clean cartoon thumbs-up: rounded-rect fist, upright capsule thumb, 3 even finger lines."""
    T = lambda pts: xf(pts, fx, fy, 0, sc)
    wrist = T([(-22, 34)])[0]
    shapes = [P_cap(IDT, sx, sy, wrist[0], wrist[1], 12),
              P_rr(T, 0, 12, 70, 56, 22),
              P_cap(T, -14, -4, -14, -42, 13)]
    p.group2(shapes, BODY)
    for yy in (4, 17, 30):
        p.stroke(T(bow(11, yy, 12, 2.5, 1)), 3.6, OUT)
    p.stroke(T([(-19, -34), (-19, -16)]), 4.5, HILITE)
    p.poly(T(ellipse_pts(-25, 18, 4, 9, 24)), HILITE)


# ------------------------------------------------------------ props

def mug_parts(mx, my, ang=0.0, sc=1.0):
    """Returns (body shapes, rim ellipse pts, coffee pts fn, handle pts)."""
    W, H = 88, 78
    bodys = [xf(rrect_pts(0, 0, W, H, 18), mx, my, ang, sc)]
    handle = [xf([(44 + 20 * math.cos(math.radians(a)), 4 + 21 * math.sin(math.radians(a)))
                  for a in range(-90, 91, 12)], mx, my, ang, sc)][0]
    return bodys, handle


def draw_mug(p, mx, my, ang=0.0, slosh=0.0, sc=1.0):
    bodys, handle = mug_parts(mx, my, ang, sc)
    p.stroke(handle, 20 * sc, OUT)
    p.stroke(handle, 10 * sc, MUG)
    p.group(bodys, MUG)
    # shine stripe
    p.stroke(xf([(-30, -16), (-30, 18)], mx, my, ang, sc), 6 * sc, MUG_HI)
    # rim and coffee
    rim = xf(ellipse_pts(0, -34, 44, 11), mx, my, ang, sc)
    p.poly(rim, OUT)
    p.poly(xf(ellipse_pts(0, -34, 40, 8), mx, my, ang, sc), (255, 214, 205, 255))
    p.poly(xf(ellipse_pts(slosh * 4, -33, 35, 6), mx, my, ang, sc), COFFEE)
    p.poly(xf(ellipse_pts(slosh * 4 - 10, -34.5, 9, 1.8), mx, my, ang, sc), (170, 110, 74, 255))
    # heart emblem
    p.group([xf(heart_pts(0, 6, 15), mx, my, ang, sc)], WHITE, ow=2.6)


def steam_wisp(p, x, y, ph, amp=7, h=44):
    k = clamp01(ph)
    pts = []
    for j in range(14):
        u = j / 13
        pts.append((x + amp * math.sin(TAU * (u * 1.1 + ph * 0.6)) * (0.4 + u), y - h * u * (0.5 + 0.5 * k)))
    if k > 0.85:
        return
    p.stroke(pts, 10, OUT)
    p.stroke(pts, 5.2, STEAM)


def cone_shapes(x, y, w, h):
    """Waffle cone: rim top-width w at y, pointed tip at y+h."""
    return [[(x - w / 2, y), (x + w / 2, y), (x + 5, y + h - 4), (x, y + h), (x - 5, y + h - 4)]]


def draw_cone(p, x, y, w=62, h=88, drip=0.0):
    sh = cone_shapes(x, y, w, h)
    p.group(sh, CONE)
    # waffle grid, clipped to the cone
    def fn(q):
        for k in range(-6, 8):
            off = k * 17
            q.line([(x - w + off, y - 4), (x + off + 4, y + h + 8)], 3.2, CONE_D)
            q.line([(x + w + off - 120 + 60, y - 4), (x - 60 + off + 4 + 60 - 60, y + h + 8)], 0.01, CONE_D)
        for k in range(-3, 9):
            off = k * 17
            q.line([(x + w - off, y - 4), (x - 4 - off + 0 * w, y + h + 8)], 3.2, CONE_D)
    p.clip(sh[0], fn)
    # rim band
    p.group([rrect_pts(x, y + 3, w + 8, 14, 6)], CONE)
    p.stroke([(x - w / 2 + 2, y + 14), (x - 4, y + h - 10)], 4, (248, 206, 140, 255))
    if drip > 0:
        dl = 12 + 24 * drip
        p.stroke([(x + 15, y + 4), (x + 17, y + 10 + dl)], 10, OUT)
        p.stroke([(x + 15, y + 4), (x + 17, y + 10 + dl)], 5.5, SCOOP_PINK)
        p.ell(x + 17, y + 11 + dl, 5, 6, SCOOP_PINK)


def scoop_pts(x, y, r, wob=0.0):
    """Round scoop with a wavy drippy skirt."""
    pts = []
    for k in range(0, 41):
        a = math.pi + math.pi * k / 40       # top half, left to right
        pts.append((x + r * math.cos(a), y + r * 0.92 * math.sin(a)))
    # right side down, then scalloped skirt back to the left
    sk = y + r * 0.42
    scallops = 5
    xs = [x + r - 2 * r * k / scallops for k in range(scallops + 1)]
    for k in range(scallops):
        xa, xb = xs[k], xs[k + 1]
        for j in range(1, 9):
            u = j / 8
            pts.append((lerp(xa, xb, u), sk + (r * 0.2 + (5 if k % 2 == 0 else 0)) * math.sin(math.pi * u)))
    return pts


def draw_scoop(p, x, y, r, color, hi=WHITE, cherry=False, sprinkles=False, sq=0.0):
    pts = scoop_pts(x, y, r)
    pts = [(x + (px - x) * (1 + sq), y + (py - y) * (1 - sq)) for px, py in pts]
    p.group([pts], color)
    p.ell(x - r * 0.45, y - r * 0.42, r * 0.2, r * 0.13, hi if color != SCOOP_CREAM else WHITE)
    p.ell(x - r * 0.22, y - r * 0.68, r * 0.07, r * 0.05, WHITE)
    if sprinkles:
        cols = [(255, 90, 120, 255), (90, 170, 255, 255), (255, 214, 90, 255), (120, 210, 120, 255)]
        for k, (dx, dy, a) in enumerate(((-12, -10, 30), (6, -14, -50), (16, -2, 70), (-4, 2, 10), (-18, 4, -30))):
            q0 = (x + dx * r / 30 - 4 * math.cos(math.radians(a)), y + dy * r / 30 - 4 * math.sin(math.radians(a)))
            q1 = (x + dx * r / 30 + 4 * math.cos(math.radians(a)), y + dy * r / 30 + 4 * math.sin(math.radians(a)))
            p.stroke([q0, q1], 4.2, cols[k % 4])
    if cherry:
        cy0 = y - r * 0.92 - 6
        p.stroke([(x + 2, cy0 - 4), (x + 12, cy0 - 20)], 6.5, OUT)
        p.stroke([(x + 2, cy0 - 4), (x + 12, cy0 - 20)], 2.6, (90, 150, 70, 255))
        p.oell(x, cy0 + 3, 11, 11, CHERRY, ow=3.6)
        p.ell(x - 4, cy0 - 1, 3.6, 3, (255, 190, 200, 255))


# ------------------------------------------------------------ stickers

def frame_hi(p, i):
    t = i / N
    sq = kf(t, [(0, 0), (0.07, -0.07), (0.17, 0.05), (0.3, -0.02), (0.42, 0), (0.7, 0), (0.8, -0.05), (0.88, 0.05), (1, 0)])
    hop = kf(t, [(0, 0), (0.08, 0), (0.18, 6), (0.3, 0), (1, 0)])
    rx, ry, cy = pose(sq, hop)
    cx = 116
    wv = kf(t, [(0, 0), (0.1, 0), (0.22, 1), (0.7, 1), (0.8, 0), (1, 0)])
    osc = math.sin(TAU * 5 * t)
    tilt = kf(t, [(0, 0), (0.74, 0), (0.84, -7), (0.95, -7), (1, 0)])
    p.rot = tilt
    dots = tuple(-4 * max(0, math.sin(TAU * 5 * t - k * 0.8)) * wv for k in range(3))
    antenna(p, cx, cy, ry, cx + 62, cy - ry - 36 - 2 * wv * osc, dots)
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx - rx + 14, cy + 22, cx - rx + 26, cy + 68, flip=-1)
    body(p, cx, cy, rx, ry)
    # wave arm (viewer's right)
    a = 30 - 4 * wv + (8 + 10 * wv) * osc
    shx, shy = cx + rx - 12, cy + 14
    L = 52
    arm_wave(p, shx, shy, shx + L * math.sin(math.radians(a)), shy - L * math.cos(math.radians(a)),
             flip=1, sc=1.0 + 0.1 * wv, extra=10 * wv * osc)
    # face
    wink = bump(t, 0.78, 0.94) > 0.3
    blink = 0.5 <= t < 0.54
    lift = 5 * wv
    brow(p, cx - 36, cy - 50 - lift, 15, -8, 5)
    brow(p, cx + 36, cy - 50 - lift, 15, 8, 5)
    if blink:
        eye_arc(p, cx - 36, cy - 12, h=6, sign=1)
    else:
        eye(p, cx - 36, cy - 14, 6, -4)
    if blink:
        eye_arc(p, cx + 36, cy - 12, h=6, sign=1)
    elif wink:
        eye_arc(p, cx + 36, cy - 10, 19, 13, -1, 8)
    else:
        eye(p, cx + 36, cy - 14, 6, -4)
    g = 1 + 0.25 * wv + 0.2 * bump(t, 0.78, 0.94)
    mouth(p, cx + 3, cy + 20, 27 * g, 22 * g, top=6, tongue=1, teeth=6)
    if wink:
        sparkle(p, cx - 78, cy - 52, 14 * bump(t, 0.78, 0.94), 0)


def frame_lol(p, i):
    t = i / N
    beats = (0.08, 0.28, 0.48, 0.72)
    m = max(bump(t, b - 0.02, b + 0.15) * (1.0 if b < 0.7 else 1.45) for b in beats)
    big = bump(t, 0.7, 0.92)
    sq = 0.05 * m + 0.04 * big
    hop = 4 * m + 2 * big
    rx, ry, cy = pose(-0.04 + sq - 0.08 * bump(t, 0.66, 0.74), hop)
    cx = 160 + 4 * math.sin(TAU * 6 * t) * (0.6 + m)
    p.rot = 4 * math.sin(TAU * 3 * t + 0.6) * (0.5 + 0.5 * m) + 3 * big
    up = kf(t, [(0, 0), (0.64, 0), (0.72, 1), (0.9, 1), (0.97, 0), (1, 0)])
    antenna(p, cx, cy, ry, cx + 60, cy - ry - 30 - 2 * m, (-3 * m, -5 * m, -3 * m), 1.0)
    feet(p, cx, cy, rx, ry)
    body(p, cx, cy, rx, ry, cheek=CHEEK_DEEP, cheek_s=1.2)
    # arms: hands slap the belly, flung up at the big laugh
    for side in (-1, 1):
        sx, sy = cx + side * (rx - 14), cy + 18
        bx, by = cx + side * 46, cy + 46 + 5 * math.sin(TAU * 6 * t + side)
        ux, uy = cx + side * (rx + 6), cy - 44 + 12 * math.sin(TAU * 6 * t + side)
        wx, wy = lerp(bx, ux, up), lerp(by, uy, up)
        arm_mitt(p, sx, sy, wx, wy, flip=-side)
    # face
    for side in (-1, 1):
        ex = cx + side * 36
        eye_arc(p, ex, cy - 10, 20, 15 + 3 * m, -1, 9.5, tilt=side * 3)
    mouth(p, cx, cy + 12, 34 + 4 * m, 14 + 26 * m + 8 * big, top=7, tongue=1, teeth=9)
    # tears of joy
    for b in beats:
        u = (t - b) / 0.2
        if 0 <= u <= 1:
            for side in (-1, 1):
                for k in range(2):
                    vx = side * (60 + 30 * k)
                    vy = -40 - 20 * k
                    x = cx + side * 44 + vx * u * 0.6
                    y = cy - 22 + vy * u * 0.6 + 120 * u * u
                    tear(p, x, y, 8 - 2 * k, 17 - 4 * k)


def frame_ok(p, i):
    t = i / N
    pop = bump(t, 0.56, 0.84)
    sq = kf(t, [(0, 0), (0.12, 0.02), (0.5, -0.05), (0.6, 0.04), (0.75, 0.01), (1, 0)])
    rx, ry, cy = pose(sq, 3 * pop)
    cx = 138
    p.rot = 2 * pop
    antenna(p, cx, cy, ry, cx + 60, cy - ry - 36 + 2 * math.sin(TAU * t), (0, 0, 0))
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx - rx + 14, cy + 22, cx - rx + 26, cy + 66, flip=-1)
    body(p, cx, cy, rx, ry)
    # thumbs up
    scp = 1.1 + 0.2 * backout(kf(t, [(0, 0), (0.5, 0), (0.62, 1), (0.84, 1), (0.95, 0), (1, 0)])) * 1.0
    fx, fy = cx + rx + 12, cy - 18 - 6 * pop
    arm_thumbs_up(p, cx + rx - 14, cy + 16, fx, fy, scp)
    # face
    wink = bump(t, 0.58, 0.9) > 0.15
    cool = 1 - pop
    brow(p, cx - 36, cy - 50 - 4 * pop, 16, -14 * cool + 10 * pop, 4 + 3 * pop)
    brow(p, cx + 36, cy - 52 - 8 * pop, 16, 3, 7)
    blink = 0.3 <= t < 0.34
    if blink:
        eye_arc(p, cx - 36, cy - 12, h=6, sign=1)
    else:
        eye(p, cx - 36, cy - 14, 6, 0, lid=0.28 * cool)
    if wink:
        eye_arc(p, cx + 36, cy - 10, 19, 13, -1, 8)
    elif blink:
        eye_arc(p, cx + 36, cy - 12, h=6, sign=1)
    else:
        eye(p, cx + 36, cy - 14, 6, 0, lid=0.28 * cool)
    if pop > 0.15:
        mouth(p, cx + 3, cy + 18, 28, 15 + 8 * pop, top=7, tongue=0.5, teeth=8)
        sparkle(p, cx + 30, cy + 38, 9 * pop, 10)    # tooth ping
    else:
        smile(p, cx + 4, cy + 18, 26, 12, 7, tilt=-6)
        p.stroke([(cx + 31, cy + 12), (cx + 34, cy + 8)], 4, OUT)
    # sparkles around the thumb
    ps = kf(t, [(0, 0), (0.58, 0), (0.7, 1), (0.88, 1), (0.95, 0), (1, 0)])
    sparkle(p, fx + 34, fy - 62, 16 * ps, 0)
    sparkle(p, fx - 40, fy - 64, 11 * ps, 20)
    sparkle(p, fx + 50, fy - 26, 9 * ps, 10)


def frame_sad(p, i):
    t = i / N
    wail = kf(t, [(0, 0), (0.55, 0), (0.66, 1), (0.9, 1), (0.99, 0), (1, 0)])
    sob = math.sin(TAU * 7 * t) * wail
    sq = -0.03 + 0.02 * math.sin(TAU * t) - 0.01 * wail + 0.025 * sob
    rx, ry, cy = pose(sq, 0, 98, 86)
    cx = 160 + 2.5 * sob
    p.rot = 2 * sob
    # puddle grows
    pw = 50 + 68 * ease(t * 1.0)
    if t > 0.95:
        pw = 50 + 68 * ease(1.0) * (1 - (t - 0.95) / 0.05)
    p.oell(cx, BOTTOM + 1, pw, 9 + 5 * ease(t), TEAR, ow=4)
    p.ell(cx - pw * 0.4, BOTTOM - 1, pw * 0.2, 2.5, TEAR_HI)
    antenna(p, cx, cy, ry, cx + 86, cy - 54 + 6 * wail, (3, 3, 3), 0.95)
    feet(p, cx, cy, rx, ry)
    body(p, cx, cy, rx, ry, cheek=CHEEK)
    ex_l, ex_r, ey = cx - 36, cx + 36, cy - 14
    # tear streams
    for side in (-1, 1):
        ex = cx + side * 36
        L = 36 + 22 * wail
        w = 8 + 3 * wail
        pts = [(ex + side * 4 * math.sin(k * 0.9 + t * TAU * 3), ey + 22 + L * k / 8) for k in range(9)]
        p.stroke(pts, w + 6, OUT)
        p.stroke(pts, w, TEAR)
        p.stroke([(pts[0][0] - 2, pts[0][1] + 4), (pts[3][0] - 2, pts[3][1])], 2.2, TEAR_HI)
        # falling drops
        for k in range(2):
            u = (t * 2 + k * 0.5 + (0.2 if side > 0 else 0)) % 1
            tear(p, ex + side * 6, ey + 22 + L + 150 * u * u * 0.6 if ey + 22 + L + 90 * u * u < BOTTOM else -50, 7, 16)
    if wail < 0.5:
        for side in (-1, 1):
            ex = cx + side * 36
            eye(p, ex, ey, 0, 7, rx=24, ry=29, pr=1.2, water=0.3 + 0.1 * math.sin(TAU * 2 * t))
        # mouth: wobbling frown with lower lip
        w = 20 + 2 * math.sin(TAU * 5 * t)
        frown(p, cx, cy + 42, w, 9 + 2 * math.sin(TAU * 5 * t), 7)
        p.stroke([(cx - w - 4, cy + 44), (cx - w - 6, cy + 49)], 4, OUT)
        p.stroke([(cx + w + 4, cy + 44), (cx + w + 6, cy + 49)], 4, OUT)
        # arms hang
        arm_mitt(p, cx - rx + 14, cy + 26, cx - rx - 6, cy + 84, flip=-1)
        arm_mitt(p, cx + rx - 14, cy + 26, cx + rx + 6, cy + 84, flip=1)
    else:
        mouth(p, cx, cy + 34, 28, 30 + 8 * sob, top=-16, tongue=1, teeth=0)
        arm_mitt(p, cx - rx + 14, cy + 22, cx - 34, cy - 8, flip=-1)
        arm_mitt(p, cx + rx - 14, cy + 22, cx + 34, cy - 8, flip=1)
        for side in (-1, 1):
            eye_chevron(p, cx + side * 36, ey - 30, side, 7, 6)
    k = 1 if wail < 0.5 else 0
    for side in (-1, 1):
        ex = cx + side * 36
        if wail < 0.5:
            brow(p, ex, ey - 44, 17, side * -24, 0, 6.5) if False else None
    if wail < 0.5:
        for side in (-1, 1):
            ex = cx + side * 36
            a = math.radians(0)
            p.stroke([(ex + side * 22, ey - 32), (ex - side * 16, ey - 50)], 6.5, OUT)


def frame_tired(p, i):
    t = i / N
    sip = kf(t, [(0, 0), (0.22, 0), (0.38, 1), (0.52, 1), (0.62, 0), (1, 0)])
    jolt = bump(t, 0.62, 0.78)
    yawn = bump(t, 0.8, 0.96)
    shake = math.sin(TAU * 7 * t) * (1.5 + 2.5 * bump(t, 0.1, 0.3) + 6 * jolt)
    sq = 0.01 * math.sin(TAU * t) - 0.04 + 0.08 * jolt + 0.05 * yawn
    rx, ry, cy = pose(sq, 0, 95, 86)
    cx = 132 + 2 * jolt * math.sin(TAU * 12 * t)
    p.rot = 3 * math.sin(TAU * t) - 3 * yawn + 2 * sip
    antenna(p, cx, cy, ry, cx + 80, cy - 52 + 4 * math.sin(TAU * t) + 8 * jolt, (3, 3, 3), 0.95)
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx - rx + 14, cy + 26, cx - rx + 26, cy + 82, flip=-1)
    body(p, cx, cy, rx, ry)
    # face
    lid = 0.52 - 0.5 * jolt - 0.0 * yawn + 0.18 * yawn
    lid = max(0.0, lid)
    for side in (-1, 1):
        ex = cx + side * 36
        ey = cy - 12
        if sip > 0.6 or yawn > 0.5:
            eye_arc(p, ex, ey + 2, 18, 7, 1 if yawn < 0.5 else -1, 7)
        else:
            eye(p, ex, ey, -side * 2, 6 - 8 * jolt, lid=lid, pr=1.0 - 0.45 * jolt, tilt=side * 6 * (1 - jolt))
        for k in (0, 1):
            p.stroke(bow(ex, ey + 33 + 4 * k, 15 - 3 * k, 4, 1), 3.6, BAG)
        brow(p, ex, cy - 50 + 3 * jolt * -2, 15, side * 14 * (1 - jolt) - 0, 0, 6)
    if yawn > 0.15:
        mouth(p, cx, cy + 22, 14 + 10 * yawn, 6 + 30 * yawn, top=-2, tongue=1)
        sweat(p, cx - 80, cy - 30, 6) if yawn > 0.5 else None
    elif jolt > 0.1:
        p.stroke([(cx - 24 + 8 * k, cy + 36 + (6 if k % 2 else -2)) for k in range(7)], 6, OUT)
    else:
        p.stroke(bow(cx, cy + 36, 13, 5, -1), 6, OUT)
    # coffee mug
    mxr, myr = cx + 66, cy + 42
    mxs, mys = cx + 46, cy + 22
    mx = lerp(mxr, mxs, sip) + shake
    my = lerp(myr, mys, sip) + 0.8 * shake
    ma = -22 * sip + shake * 0.8
    sl = math.sin(TAU * 7 * t) * (1 + 3 * jolt) + 3 * sip
    shx, shy = cx + rx - 14, cy + 30
    for ph, off in ((0, -14), (0.5, 12)):
        steam_wisp(p, mx + off, my - 48, (t * 2 + ph) % 1, 6 + 5 * jolt, 52)
    T = lambda pts: xf(pts, mx, my, ma, 1.0)
    hc = T([(54, 6)])[0]
    p.cap(shx, shy, hc[0], hc[1], 12, BODY)
    draw_mug(p, mx, my, ma, sl)
    # mitten wrapped round the handle: 3 fingers in front, thumb pressed on the mug side
    p.group2([P_cap(T, 48, -15, 29, -13, 8.5)], BODY)
    p.group2([P_rr(T, 54, 7, 28, 44, 13)], BODY)
    for yy in (-2, 14):
        p.stroke(T([(46, yy), (58, yy)]), 3.4, OUT)
    p.poly(T(ellipse_pts(48, -6, 3.5, 6, 20)), HILITE)
    # coffee drops flying out when it shakes hard
    if jolt > 0.2:
        for k in range(3):
            u = (t * 6 + k / 3) % 1
            p.oell(mx - 20 + 22 * k + 20 * (k - 1) * u, my - 44 - 40 * u + 60 * u * u, 4.4, 4.4, COFFEE, ow=2.2)
    elif abs(sl) > 2.5 and sip < 0.1:
        u = (t * 7) % 1
        p.oell(mx + 28, my - 42 - 18 * u + 40 * u * u, 4.2, 4.2, COFFEE, ow=2.2)


def frame_sleeping(p, i):
    t = i / N
    inflate = kf(t, [(0, 0.0), (0.68, 1.0)])
    popped = t >= 0.7
    breath = math.sin(TAU * t * 2)
    startle = kf(t, [(0, 0), (0.7, 0), (0.74, 1), (0.84, 1), (0.95, 0.15), (1, 0)])
    sq = -0.01 * breath * (1 - startle) + 0.05 * startle
    hop = 8 * bump(t, 0.7, 0.82)
    rx, ry, cy = pose(sq + 0.0, hop)
    cx = 130
    p.rot = -6 * (1 - startle) + 3 * startle + 2 * math.sin(TAU * t * 2) * (1 - startle) + 5 * bump(t, 0.9, 1.0) * 0
    antenna(p, cx, cy, ry, cx - 66, cy - ry - 28 + 4 * startle, (0, 0, 0), 1.0)
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx - rx + 14, cy + 30, cx - rx + 12, cy + 80, flip=-1)
    arm_mitt(p, cx + rx - 14, cy + 30, cx + rx - 4, cy + 80, flip=1)
    body(p, cx, cy, rx, ry)
    ey = cy - 12
    lx = 12
    ex1, ex2 = cx - 24, cx + 48
    eyes_open = startle
    for ex in (ex1, ex2):
        if eyes_open > 0.35:
            eye(p, ex, ey, 0, 0, rx=23, ry=29, pr=0.55 + 0.4 * (1 - startle) + 0.0, lid=max(0.0, 0.45 - startle) if startle < 0.95 else 0)
        else:
            eye_arc(p, ex, ey + 2, 18, 8, 1, 6.5)
    # brows
    brow(p, ex1, ey - 38 - 8 * startle, 15, -6 - 12 * startle, 4 * startle)
    brow(p, ex2, ey - 38 - 8 * startle, 15, 6 + 12 * startle, 4 * startle)
    nx, ny = cx + 78, cy + 14
    if startle > 0.4:
        mouth(p, cx + 22, cy + 34, 12, 15 * startle + 3, top=-3, tongue=0.0)
        sweat(p, cx - 82, cy - 40, 8)
    else:
        mouth(p, cx + 22, cy + 34, 8 + 1.5 * breath, 5 + 2.5 * (breath + 1), top=0, tongue=0.0)
    # snot bubble from the nostril
    if not popped:
        f = ease(inflate)
        r = 5 + 41 * f
        r *= 1 + 0.05 * breath * f
        bx2, by2 = nx + r * 0.9, ny - 2 - r * 0.1
        p.ell(nx, ny, 4, 3.2, OUT)
        p.ell(bx2, by2, r + 4, r + 4, OUT)
        p.ell(bx2, by2, r, r, (226, 242, 255, 255))
        p.ell(bx2 + r * 0.1, by2 + r * 0.12, r * 0.78, r * 0.78, (240, 250, 255, 255))
        p.ell(bx2 - r * 0.38, by2 - r * 0.42, r * 0.2, r * 0.12, WHITE)
        p.ell(bx2 - r * 0.1, by2 - r * 0.7, r * 0.07, r * 0.05, WHITE)
    else:
        u = clamp01((t - 0.7) / 0.2)
        p.ell(nx, ny, 4, 3.2, OUT)
        if u < 0.95:
            R = 46 + 20 * u
            bx2, by2 = nx + 34, ny - 6
            k = 1.0 if u < 0.55 else (0.95 - u) / 0.4
            pts = []
            for kk in range(24):
                a = math.radians(15 * kk + 8 * u)
                rr = (R if kk % 2 == 0 else R * 0.55) * k
                pts.append((bx2 + rr * math.cos(a), by2 + rr * math.sin(a)))
            if k > 0.05:
                p.group([pts], (226, 242, 255, 255), ow=OW)
                p.ell(bx2, by2, R * 0.28 * k, R * 0.28 * k, WHITE)
        sparkle(p, nx + 24, ny - 44, 16 * bump(t, 0.7, 0.8), 0)
    # zzz (only while sleeping)
    for k in range(3):
        ph = (t * 1 + k / 3) % 1
        s = 12 + 12 * ph
        if ph > 0.85:
            s *= (1 - ph) / 0.15
        if ph < 0.1:
            s *= ph / 0.1
        if startle < 0.3:
            zed(p, cx + 4 + 50 * ph, cy - ry + 14 - 48 * ph, s, 6.5)


def frame_kiss(p, i):
    t = i / N
    throw = kf(t, [(0, 0), (0.18, 0), (0.3, 1), (0.42, 1), (0.54, 2), (0.66, 2), (0.76, 0), (1, 0)])
    hearts_on = bump(t, 0.38, 0.9)
    he = kf(t, [(0, 0), (0.7, 0), (0.78, 1), (0.9, 1), (0.97, 0), (1, 0)])
    sq = 0.03 * math.sin(TAU * 2 * t) - 0.03 * bump(t, 0.2, 0.32) + 0.04 * bump(t, 0.5, 0.6)
    rx, ry, cy = pose(sq, 2 * bump(t, 0.5, 0.62))
    cx = 140
    p.rot = 3 * kf(t, [(0, 0), (0.25, 3), (0.5, -4), (0.75, 0), (1, 0)]) + 3 * he
    antenna(p, cx, cy, ry, cx + 60, cy - ry - 34, (0, 0, 0))
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx - rx + 14, cy + 22, cx - rx + 26, cy + 66, flip=-1)
    body(p, cx, cy, rx, ry, cheek=CHEEK_DEEP, cheek_s=1.2 + 0.2 * he)
    # face
    pucker = clamp01(kf(t, [(0, 0), (0.14, 0), (0.24, 1), (0.52, 1), (0.6, 0.0), (1, 0)]))
    for side in (-1, 1):
        ex = cx + side * 36
        if he > 0.05:
            eye_heart(p, ex, cy - 12, 24 * backout(he) * (1 + 0.1 * math.sin(TAU * 8 * t)))
        elif side < 0 or t < 0.62 or t > 0.9:
            eye_arc(p, ex, cy - 8, 19, 13, -1, 8.5)
        else:
            eye_arc(p, ex, cy - 8, 19, 13, -1, 8.5)
    brow(p, cx - 36, cy - 46, 15, -6, 4)
    brow(p, cx + 36, cy - 46, 15, 6, 4)
    mx2, my2 = cx + 6, cy + 26
    if pucker > 0.3:
        ps = 1 + 0.12 * math.sin(TAU * 4 * t)
        p.oell(mx2 + 6, my2, 12 * ps, 10 * ps, HEART, ow=3.4)
        p.ell(mx2 + 6, my2, 4.5, 3.4, OUT)
        p.ell(mx2 + 2, my2 - 4, 3.4, 2, (255, 190, 210, 255))
    else:
        smile(p, mx2, my2 - 6, 22, 12, 6.5)
    # blowing-a-kiss hand: flat to the mouth, then flung out
    sx, sy = cx + rx - 14, cy + 20
    if throw <= 1:
        wx, wy = lerp(cx + rx + 22, cx + 52, throw), lerp(cy + 14, cy + 36, throw)
    else:
        k = throw - 1
        wx, wy = lerp(cx + 52, cx + rx + 26, k), lerp(cy + 36, cy - 14, k)
    if throw > 1.3:
        arm_wave(p, sx, sy, wx, wy, flip=1, sc=0.55)
    else:
        arm_mitt(p, sx, sy, wx, wy, flip=1)
    u = clamp01((t - 0.56) / 0.16)
    if u > 0 and t < 0.97:
        hx = lerp(wx + 8, 252, ease(u))
        hy = lerp(wy - 20, 62, ease(u))
        hs = (12 + 20 * backout(u)) * (1 + 0.08 * math.sin(TAU * 6 * t))
        if t > 0.9:
            hs *= (0.97 - t) / 0.07
        if hs > 1:
            p.group([heart_pts(hx, hy, hs)], HEART, ow=4)
            p.ell(hx - hs * 0.45, hy - hs * 0.4, hs * 0.16, hs * 0.1, WHITE)
    for k in range(3):
        ph = (t * 1.5 + k / 3) % 1
        if hearts_on > 0.05 and t > 0.45:
            hx = cx + 90 + 50 * ph + 10 * k
            hy = cy - 20 - 90 * ph - 12 * k
            s = 9 * (1 - 0.3 * ph) * min(1, ph * 6) * min(1, (1 - ph) * 5 + 0.3)
            if s > 1:
                p.group([heart_pts(hx, hy, s)], HEART, ow=3)


def frame_icecream(p, i):
    t = i / N
    f1 = kf(t, [(0, 0), (0.1, 1)])                          # scoop pops in
    lick = bump(t, 0.1, 0.34)
    wob = kf(t, [(0, 0), (0.36, 0), (0.44, 1), (0.52, 1.0), (0.56, 1.0)])
    fall = clamp01((t - 0.52) / 0.12)
    splat = t >= 0.64
    sp = clamp01((t - 0.64) / 0.06)
    mood = kf(t, [(0, 0), (0.36, 0), (0.46, 0.6), (0.64, 1), (0.9, 1), (0.99, 0), (1, 0)])
    sq = 0.03 * lick + 0.05 * bump(t, 0.64, 0.74) * -1 - 0.03 * mood
    rx, ry, cy = pose(sq, 0, 95, 88)
    cx = 118
    p.rot = -2 * mood + 2 * lick
    antenna(p, cx, cy, ry, cx + 34, cy - ry - 38 - 4 * mood, (0, 0, 0), 0.95)
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx - rx + 14, cy + 24, cx - rx + 26, cy + 76, flip=-1)
    body(p, cx, cy, rx, ry)
    # cone held upright in front, mitten wrapped round it
    k = lick * (1 - fall)
    hx = lerp(cx + rx + 34, cx + rx + 24, k)
    hy0 = cy + 40 - 4 * k
    rim = hy0 - 52
    p.cap(cx + rx - 14, cy + 20, hx - 20, hy0 + 2, 12, BODY)
    draw_cone(p, hx, rim, 68, 108, drip=ease((t - 0.2) / 0.5))
    s1x, s1y = hx, rim - 17
    draw_scoop(p, s1x, s1y, 36, SCOOP_PINK, sprinkles=True)
    if f1 > 0.01 and not splat:
        slide = ease(clamp01((t - 0.36) / 0.16))
        if fall > 0:
            fx = lerp(s1x + 24, hx - 20, fall)
            fy = (rim - 64) + (BOTTOM - 16 - (rim - 64)) * fall * fall
            draw_scoop(p, fx, fy, 33 * backout(f1), SCOOP_CREAM, cherry=True, sq=-0.15 * fall)
        else:
            draw_scoop(p, s1x + 24 * slide, rim - 68 + 4 * slide, 33 * backout(f1), SCOOP_CREAM, cherry=True)
    # thumb on the far side, fingers curled in front of the cone
    p.group2([P_cap(IDT, hx + 25, hy0 - 4, hx + 31, hy0 - 24, 8.5)], BODY)
    p.group2([P_rr(IDT, hx, hy0 + 2, 62, 34, 16)], BODY)
    for dx in (-15, 0, 15):
        p.stroke([(hx + dx, hy0 - 14), (hx + dx, hy0 - 3)], 3.6, OUT)
    p.poly(ellipse_pts(hx - 22, hy0 - 6, 4.5, 3, 20), HILITE)
    # splat on the floor
    if splat:
        u = 1.0 if t < 0.9 else clamp01(1 - (t - 0.9) / 0.1)
        sx, sy = hx - 22, BOTTOM - 4
        spw = 52 * backout(sp) * u
        sph = 15 * u
        if spw > 2:
            pts = []
            for kk in range(40):
                a = TAU * kk / 40
                rr = 1 + 0.18 * math.sin(a * 5 + 0.7) + 0.08 * math.sin(a * 3)
                pts.append((sx + spw * rr * math.cos(a), sy + sph * rr * math.sin(a)))
            p.group([pts], SCOOP_CREAM)
            for dx, dy, rr in ((-34, -14, 5), (30, -20, 4), (6, -26, 4.4)):
                if sp > 0.3:
                    p.oell(sx + dx * u, sy + dy * u * sp, rr * u, rr * u, SCOOP_CREAM, ow=2.6)
            p.oell(sx + 4 * u, sy - 12 * u, 11 * u, 9 * u, CHERRY, ow=3.2)
    # face
    ey = cy - 14
    shock = clamp01((mood - 0.4) / 0.4)
    for side in (-1, 1):
        ex = cx + side * 36
        if shock > 0.5:
            eye(p, ex, ey, 1.5 * math.sin(TAU * 9 * t), 3, rx=25, ry=31, pr=0.5)
            brow(p, ex, ey - 46, 17, side * 8, 7, 6.5)
        else:
            eye(p, ex, ey, 6 + 6 * wob, -6 + 10 * mood, rx=23, ry=28, pr=1.1)
            brow(p, ex, ey - 44 + 4 * mood, 16, side * -18 * mood, 4 * (1 - mood))
    if shock > 0.5:
        wob_m = 3 * math.sin(TAU * 8 * t)
        mouth(p, cx, cy + 30, 17, 24 + wob_m, top=-4, tongue=0.5)
        u = (t * 2.2) % 1
        tear(p, cx + 44, ey + 36 + 40 * u * u, 13 * (1 - 0.2 * u), 30 * (1 - 0.2 * u))
        sweat(p, cx - 80, cy - 30, 8)
    else:
        mouth(p, cx + 6, cy + 18, 25 + 4 * lick, 20 + 9 * lick, top=6, tongue=1.0, teeth=6)


# ------------------------------------------------------------ driver

FRAMES = {
    "hi": frame_hi,
    "lol": frame_lol,
    "ok": frame_ok,
    "sad": frame_sad,
    "tired": frame_tired,
    "sleeping": frame_sleeping,
    "kiss": frame_kiss,
    "icecream": frame_icecream,
}
EMOJI = {
    "hi": "\U0001F44B", "lol": "\U0001F602", "ok": "\U0001F44D", "sad": "\U0001F622",
    "tired": "\U0001F971", "sleeping": "\U0001F634", "kiss": "\U0001F618", "icecream": "\U0001F366",
}
# four key frames per sticker for the preview; the third doubles as the 120 px hero frame
KEYS = {
    "hi": [0, 8, 12, 25],
    "lol": [3, 9, 17, 24],
    "ok": [2, 14, 19, 24],
    "sad": [2, 12, 21, 26],
    "tired": [4, 13, 19, 26],
    "sleeping": [2, 14, 22, 27],
    "kiss": [3, 11, 18, 25],
    "icecream": [3, 10, 13, 19],
}


def render(name, i):
    p = Pen()
    p.rot = 0.0
    FRAMES[name](p, i)
    img = p.img
    if abs(p.rot) > 0.01:
        img = img.rotate(-p.rot, center=(160 * S, 262 * S), resample=Image.BICUBIC)
    return img.resize((SIZE, SIZE), Image.LANCZOS)


def save_webp(frames, path):
    q = 80
    while True:
        frames[0].save(path, save_all=True, append_images=frames[1:], duration=FRAME_MS,
                       loop=0, lossless=False, quality=q, method=4, alpha_quality=100)
        if os.path.getsize(path) <= MAX_BYTES or q <= 30:
            break
        q -= 5
    return q


def load_font(size):
    for cand in ("C:/Windows/Fonts/arialbd.ttf", "C:/Windows/Fonts/arial.ttf"):
        if os.path.exists(cand):
            return ImageFont.truetype(cand, size)
    return ImageFont.load_default()


def make_preview(frames_by, names, path):
    cell, gap, group_gap, pad, label_h = 120, 8, 30, 20, 28
    group_w = 4 * cell + 3 * gap
    width = pad * 2 + 4 * group_w + 3 * group_gap
    row_h = label_h + cell + pad
    halves = [names[0:4], names[4:8]]
    themes = [((244, 246, 248, 255), (30, 43, 56, 255)), ((27, 33, 41, 255), (235, 240, 245, 255))]
    sheet = Image.new("RGBA", (width, row_h * 5), (0, 0, 0, 255))
    d = ImageDraw.Draw(sheet)
    font = load_font(18)
    r = 0
    for bg, fg in themes:
        for half in halves:
            y0 = r * row_h
            d.rectangle([0, y0, width, y0 + row_h], fill=bg)
            for g, name in enumerate(half):
                x0 = pad + g * (group_w + group_gap)
                d.text((x0, y0 + 4), name, font=font, fill=fg)
                for k, idx in enumerate(KEYS[name]):
                    th = frames_by[name][idx].resize((cell, cell), Image.LANCZOS)
                    sheet.alpha_composite(th, (x0 + k * (cell + gap), y0 + label_h))
            r += 1
    # actual-size row: hero frames at 120 px, light then dark
    y0 = r * row_h
    half_w = width // 2
    for j, (bg, fg) in enumerate(themes):
        d.rectangle([j * half_w, y0, (j + 1) * half_w, y0 + row_h], fill=bg)
        d.text((j * half_w + 10, y0 + 4), "actual size 120 px", font=font, fill=fg)
        for k, name in enumerate(names):
            th = frames_by[name][KEYS[name][2]].resize((120, 120), Image.LANCZOS)
            sheet.alpha_composite(th, (j * half_w + 6 + k * 124, y0 + label_h))
    sheet.convert("RGB").save(path)


def main():
    names = list(FRAMES)
    only = sys.argv[1:]
    frames_by = {}
    for name in names:
        if only and name not in only:
            continue
        frames = [render(name, i) for i in range(N)]
        frames_by[name] = frames
        q = save_webp(frames, os.path.join(OUT_DIR, name + ".webp"))
        print(name, "quality", q, os.path.getsize(os.path.join(OUT_DIR, name + ".webp")))
    if len(frames_by) == len(names):
        make_preview(frames_by, names, os.path.join(OUT_DIR, "preview.png"))
    else:
        make_preview_partial(frames_by, os.path.join(OUT_DIR, "_dbg.png"))
    pack = {"id": "yappers-mascot", "name": "Yapper", "author": "Yappers", "license": "CC0-1.0",
            "stickers": [{"file": n + ".webp", "emoji": EMOJI[n]} for n in names]}
    with open(os.path.join(OUT_DIR, "pack.json"), "w", encoding="utf-8") as f:
        f.write(json.dumps(pack, ensure_ascii=False, separators=(",", ":")))


def make_preview_partial(frames_by, path):
    rows = list(frames_by)
    sheet = Image.new("RGBA", (6 * 320, 320 * len(rows)), (244, 246, 248, 255))
    for r, name in enumerate(rows):
        idxs = list(range(0, N, 5))
        for k, idx in enumerate(idxs):
            sheet.alpha_composite(frames_by[name][idx], (k * 320, r * 320))
    sheet.convert("RGB").save(path)


if __name__ == "__main__":
    main()
