"""20 extra Yappers mascot stickers (same primitives, same 5 px outline)."""
import math

from PIL import ImageFont

from make_stickers import *  # noqa: F401,F403
from make_stickers import (BODY, BUBBLE, BAG, CHEEK, CHEEK_DEEP, HEART, HILITE, IDT, OUT, OW,
                           P_cap, P_el, P_rr, Pen, S, SIZE, SPARK, STEAM, TAU, TEAR, TONGUE, WHITE,
                           antenna, arm_mitt, arm_thumbs_up, arm_wave, bow, brow, bump, backout,
                           clamp01, draw_mug, ease, ellipse_pts, eye, eye_arc, eye_heart, feet, frown,
                           heart_pts, kf, lerp, mouth, rrect_pts, smile, sparkle, star_pts, steam_wisp,
                           sweat, tear, xf, zed, capsule_pts, drop_pts, N, BOTTOM, RX, RY, pose)

RED = (238, 72, 72, 255)
RED_HI = (255, 160, 150, 255)
ORANGE = (255, 122, 48, 255)
YELLOW = (255, 206, 70, 255)
GOLD = (255, 205, 64, 255)
GOLD_D = (232, 160, 30, 255)
GREEN = (60, 190, 110, 255)
CREAM = (255, 243, 200, 255)
DUST = (226, 232, 240, 255)
CONF = [(255, 96, 140, 255), (255, 209, 102, 255), (124, 200, 255, 255), (130, 215, 120, 255),
        (190, 150, 255, 255), (255, 150, 70, 255)]


def rnd(k):
    return (math.sin(k * 127.1 + 311.7) * 43758.5453) % 1.0


def pose2(sq=0.0, hop=0.0, rx0=RX, ry0=RY, bottom=BOTTOM):
    ry = ry0 * (1 + sq)
    rx = rx0 * (1 - 0.8 * sq)
    return rx, ry, bottom - ry - 8 - hop


_fonts = {}


def fnt(px):
    f = _fonts.get(px)
    if f is None:
        try:
            f = ImageFont.truetype("C:/Windows/Fonts/arialbd.ttf", px)
        except OSError:
            f = ImageFont.load_default()
        _fonts[px] = f
    return f


def text(p, x, y, s, size, fill=OUT):
    p.d.text(p.pt(x, y), s, font=fnt(int(round(size * S))), fill=fill, anchor="mm")


# ---- bubble contents
def c_text(s, size):
    return lambda p, x, y, k: text(p, x, y + 1.5 * k, s, size * k)


def c_x(p, x, y, k):
    a = [(x - 10 * k, y - 10 * k), (x + 10 * k, y + 10 * k)]
    b = [(x - 10 * k, y + 10 * k), (x + 10 * k, y - 10 * k)]
    for pts in (a, b):
        p.stroke(pts, 14 * k, OUT)
    for pts in (a, b):
        p.stroke(pts, 8.5 * k, RED)


def c_check(p, x, y, k):
    pts = [(x - 12 * k, y + 1 * k), (x - 4 * k, y + 10 * k), (x + 13 * k, y - 10 * k)]
    p.stroke(pts, 14 * k, OUT)
    p.stroke(pts, 8.5 * k, GREEN)


def c_bulb(p, x, y, k):
    for a in (-150, -110, -70, -30):
        r = math.radians(a)
        p0 = (x + 0 + 36 * k * math.cos(r) * 1.0, y - 2 * k + 30 * k * math.sin(r))
        p1 = (x + 52 * k * math.cos(r), y - 2 * k + 44 * k * math.sin(r))
        p.stroke([p0, p1], 9 * k, OUT)
        p.stroke([p0, p1], 4.5 * k, ORANGE)
    p.oell(x, y - 3 * k, 11 * k, 12 * k, (255, 250, 214, 255), ow=3.4)
    p.ell(x - 4 * k, y - 7 * k, 3 * k, 4 * k, WHITE)
    p.group2([P_rr(IDT, x, y + 11 * k, 13 * k, 8 * k, 3 * k)], (190, 200, 212, 255), ow=2.8)


def ant(p, cx, cy, rx, ry, bx, by, sc=1.0, content=None, pop=1.0, side=1, dots=(0, 0, 0), bw=27, bh=23):
    p.cap(cx + 30 * side, cy - ry + 12, bx, by + 12 * sc, 6, BODY)
    k = sc * pop
    if k < 0.05:
        return
    p.oell(bx, by, bw * k, bh * k, BUBBLE)
    p.ell(bx - bw * 0.44 * k, by - bh * 0.3 * k, 7 * k, 3.5 * k, (255, 236, 180, 255))
    if content is None:
        for j, dx in enumerate((-10, 0, 10)):
            p.ell(bx + dx * k, by + dots[j] * k, 4.5 * k, 4.5 * k, OUT)
    else:
        content(p, bx, by, k)


def body_o(p, cx, cy, rx, ry, cheek=CHEEK, cheeks=True, cheek_s=1.0, fill=BODY, hi=HILITE):
    p.oell(cx, cy, rx, ry, fill)
    p.ell(cx - rx * 0.59, cy - ry * 0.66, 16, 9, hi)
    p.ell(cx - rx * 0.31, cy - ry * 0.8, 5, 3, hi)
    if cheeks:
        p.ell(cx - rx * 0.65, cy + 22, 14 * cheek_s, 9.5 * cheek_s, cheek)
        p.ell(cx + rx * 0.65, cy + 22, 14 * cheek_s, 9.5 * cheek_s, cheek)


def hang(p, cx, cy, rx, left=True, right=True, swing=0.0):
    if left:
        arm_mitt(p, cx - rx + 14, cy + 22, cx - rx + 26 + swing, cy + 66, flip=-1)
    if right:
        arm_mitt(p, cx + rx - 14, cy + 22, cx + rx - 26 - swing, cy + 66, flip=1)


def burst_pts(cx, cy, R, r, n=12, ang=0.0):
    pts = []
    for k in range(2 * n):
        a = math.radians(ang + 180 * k / n)
        rr = R if k % 2 == 0 else r
        pts.append((cx + rr * math.cos(a), cy + rr * math.sin(a)))
    return pts


def ray(p, x1, y1, x2, y2, w=4.0):
    p.stroke([(x1, y1), (x2, y2)], w + 5, OUT)
    p.stroke([(x1, y1), (x2, y2)], w, STEAM)


def confetti(p, x0, y0, u, n, seed, spread=90, grav=140, size=5.0, sector=(-150, -30)):
    if u <= 0 or u >= 1:
        return
    for k in range(n):
        a = math.radians(sector[0] + (sector[1] - sector[0]) * rnd(k * 3 + seed))
        sp = 0.4 + 0.6 * rnd(k * 7 + seed + 1)
        x = x0 + math.cos(a) * spread * sp * u
        y = y0 + math.sin(a) * spread * sp * u + grav * u * u * 0.6
        s = size * (1 - max(0.0, (u - 0.7) / 0.3))
        if s < 0.6:
            continue
        ang = rnd(k + seed) * TAU + u * 6
        dx, dy = math.cos(ang) * s, math.sin(ang) * s
        p.group2([P_cap(IDT, x - dx, y - dy, x + dx, y + dy, 2.8)], CONF[k % len(CONF)], ow=2.2)


def note(p, x, y, s, col):
    if s < 0.3:
        return
    T = lambda pts: xf(pts, x, y, 0, s)
    p.group2([P_el(lambda pts: xf(pts, x, y, -20, s), 0, 0, 9, 6.5), P_rr(T, 7.5, -16, 4.5, 30, 2.2)], col, ow=3.0)
    fl = T([(9.5, -31), (22, -20), (23, -8), (9.5, -22)])
    p.poly(fl, OUT)
    p.stroke(T([(9.5, -31), (21, -18), (20, -6)]), 5.0, OUT)
    p.stroke(T([(9.5, -31), (21, -18), (20, -6)]), 2.6, col)


def trophy(p, x, y, sc=1.0):
    T = lambda pts: xf(pts, x, y, 0, sc)
    for sd in (-1, 1):
        h = T([(sd * 25 + sd * 10 * math.cos(math.radians(a)), -18 + 10 * math.sin(math.radians(a))) for a in range(-90, 91, 15)])
        if sd < 0:
            h = T([(-25 - 10 * math.cos(math.radians(a)), -18 + 10 * math.sin(math.radians(a))) for a in range(-90, 91, 15)])
        p.stroke(h, 13 * sc, OUT)
        p.stroke(h, 6.5 * sc, GOLD_D)
    bowl = [(24 * math.cos(math.radians(a)), -30 + 34 * math.sin(math.radians(a))) for a in range(0, 181, 6)]
    bowl = [(-22, -30), (22, -30)] + bowl[1:-1][::1]
    p.group2([lambda g: T(bowl_pts(g)), P_rr(T, 0, 10, 10, 14, 3), P_rr(T, 0, 22, 36, 11, 4)], GOLD, ow=OW * 0.8)
    p.stroke(T([(-16, -24), (-14, -8)]), 4.5 * sc, (255, 240, 170, 255))
    p.group2([lambda g: T(star_pts(6, -10, 8 + g, 3.6 + g * 0.5))], WHITE, ow=2.0)


def bowl_pts(g):
    pts = [(-24 - g, -30 - g), (24 + g, -30 - g)]
    for a in range(0, 181, 6):
        r = math.radians(a)
        pts.append(((24 + g) * math.cos(r), -30 + (34 + g) * math.sin(r)))
    return pts


def fist_shapes(T, w=46, h=42):
    return [P_rr(T, 0, 0, w, h, 16)]


def arm_fist(p, sx, sy, fx, fy, sc=1.0):
    T = lambda pts: xf(pts, fx, fy, 0, sc)
    wr = T([(0, 18)])[0]
    p.group2([P_cap(IDT, sx, sy, wr[0], wr[1], 12), P_rr(T, 0, 0, 48, 44, 17)], BODY)
    for dx in (-8, 4, 16):
        p.stroke(T([(dx, -16), (dx, -4)]), 3.4, OUT)
    p.group2([P_cap(T, -14, 8, 8, 9, 7)], BODY)
    p.poly(T(ellipse_pts(-16, -4, 3.5, 6, 20)), HILITE)


def finger_gun(p, sx, sy, gx, gy, side, up=0.0, sc=1.0):
    ang = -up * side
    T = lambda pts: xf(pts, gx, gy, ang, sc, side)
    wr = T([(-8, 8)])[0]
    shapes = [P_cap(IDT, sx, sy, wr[0], wr[1], 12), P_rr(T, 0, 6, 44, 38, 15),
              P_cap(T, 10, -6, 44, -10, 8.5), P_cap(T, 2, -10, 4, -30, 7)]
    p.group2(shapes, BODY)
    p.stroke(T([(-6, 14), (8, 14)]), 3.2, OUT)
    p.stroke(T([(-6, 22), (8, 22)]), 3.2, OUT)
    return T([(52, -10)])[0]


def flame(p, x, y, w, h, t, ph, k=1.0):
    hh = h * k * (1 + 0.16 * math.sin(TAU * 3 * t + ph * 1.7))
    sw = math.sin(TAU * 2 * t + ph) * w * 0.28

    def shape(wf, hf):
        n = 20
        L, R = [], []
        for j in range(n + 1):
            u = j / n
            yy = y - hh * hf * u
            xx = x + sw * u * u * hf
            wp = (w * wf / 2) * math.cos(u * math.pi / 2) ** 0.8 * (1 + 0.12 * math.sin(u * 9 + ph + TAU * 2 * t))
            L.append((xx - wp, yy))
            R.append((xx + wp, yy))
        base = [(x + (w * wf / 2) * math.cos(math.radians(a)), y + 7 * wf * math.sin(math.radians(a))) for a in range(0, 181, 15)]
        return L + R[::-1] + base

    p.group([shape(1.0, 1.0)], ORANGE, ow=OW)
    p.poly(shape(0.52, 0.6), YELLOW)


def eyes_normal(p, cx, ey, lx=0, ly=0, **kw):
    for side in (-1, 1):
        eye(p, cx + side * 36, ey, lx, ly, **kw)


# =============================================================== stickers

def f_fine(p, i):
    t = i / N
    rx, ry, cy = pose(-0.03 + 0.01 * math.sin(TAU * t), 0, 95, 86)
    cx = 150
    big = kf(t, [(0, 1), (0.55, 1), (0.8, 1.3), (0.95, 1.3), (1, 1)])
    sip = kf(t, [(0, 0), (0.22, 0), (0.36, 1), (0.48, 1), (0.6, 0), (1, 0)])
    cup = kf(t, [(0, 0), (0.05, 1), (0.6, 1), (0.68, 0), (1, 0)])
    thumb = kf(t, [(0, 0), (0.64, 0), (0.74, 1), (0.93, 1), (0.99, 0), (1, 0)])
    for fx, fy, w, h, ph in [(cx - 100, BOTTOM - 6, 58, 104, 0), (cx + 104, BOTTOM - 6, 58, 112, 1.3),
                             (cx - 56, BOTTOM - 40, 48, 124, 2.1), (cx + 62, BOTTOM - 40, 48, 118, 3.2)]:
        flame(p, fx, fy, w, h, t, ph, big)
    antenna(p, cx, cy, ry, cx + 70, cy - ry - 30, (0, 0, 0), 0.95)
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx - rx + 14, cy + 26, cx - rx + 26, cy + 70, flip=-1)
    body_o(p, cx, cy, rx, ry)
    ey = cy - 12
    closed = sip > 0.6
    for side in (-1, 1):
        ex = cx + side * 36
        if closed:
            eye_arc(p, ex, ey + 2, 18, 7, 1, 7)
        else:
            eye(p, ex, ey, -3, 3, lid=0.34)
        brow(p, ex, cy - 47, 15, side * 6 * (1 + 0 * t), 0, 6)
    if t > 0.7:
        mouth(p, cx, cy + 22, 24, 12, top=5, tongue=0, teeth=7)
        sweat(p, cx - 84, cy - 30 + 4 * math.sin(TAU * 4 * t), 8)
        sweat(p, cx + 86, cy - 44 + 4 * math.sin(TAU * 4 * t + 2), 7)
    else:
        smile(p, cx, cy + 26, 14, 6, 6.5)
    # tea cup
    if cup > 0.02:
        mx = lerp(cx + 100, cx + 54, sip)
        my = lerp(cy + 8, cy + 24, sip)
        ma = -16 * sip
        steam_wisp(p, mx - 6, my - 36 * cup, (t * 2) % 1, 5, 40)
        draw_mug(p, mx, my, ma, 0, 0.82 * cup)
        arm_mitt(p, cx + rx - 30, cy + 70, mx + 10, my + 18, flip=1)
    elif thumb > 0.02:
        arm_thumbs_up(p, cx + rx - 14, cy + 16, cx + rx + 14, cy - 12, 1.05 * backout(thumb))
    else:
        arm_mitt(p, cx + rx - 14, cy + 22, cx + rx - 26, cy + 66, flip=1)
    for fx, fy, w, h, ph in [(cx - 64, BOTTOM + 4, 36, 54, 4.0), (cx + 66, BOTTOM + 4, 36, 48, 5.1)]:
        flame(p, fx, fy, w, h, t, ph, big)


def f_melt(p, i):
    t = i / N
    m = kf(t, [(0, 0), (0.1, 0), (0.62, 1), (0.86, 1), (0.96, 0), (1, 0)])
    ry = 86 * (1 - 0.8 * m) + 2
    rx = 95 * (1 + 0.25 * m)
    cy = BOTTOM - 8 - ry
    cx = 160
    ey = cy - 14 - 12 * m
    antenna(p, cx, cy, ry, cx + 60 + 24 * m, cy - ry - 40 + 8 * m, (3 * m, 3 * m, 3 * m))
    if m < 0.9:
        for side in (-1, 1):
            wx = lerp(cx + side * (rx - 26), cx + side * rx * 0.95, m)
            wy = lerp(cy + 66, BOTTOM - 14, m)
            arm_mitt(p, cx + side * (rx * 0.85), cy + ry * 0.25, wx, wy, flip=side)
    if m < 0.85:
        for side in (-1, 1):
            p.oell(cx + side * 36 * (1 + 0.3 * m), cy + ry - 6, 24, 14 * (1 - m) + 1, BODY)
    if m > 0.1:
        p.oell(cx, BOTTOM - 10, rx * (1 + 0.2 * m), 10 * m, BODY)
    body_o(p, cx, cy, rx, ry, cheeks=m < 0.4, cheek_s=max(0.01, 1 - m / 0.4))
    blink = (0.72 <= t < 0.77) or (0.8 <= t < 0.84)
    for side in (-1, 1):
        ex = cx + side * 36
        if blink:
            eye_arc(p, ex, ey + 4, 17, 5, 1, 7)
        else:
            eye(p, ex, ey, 0, -5 - 2 * m, lid_low=0.1 * m)
        if m < 0.9:
            brow(p, ex, ey - 36 - 8 * m, 15, -side * 14, 0, 6)
    if m < 0.55:
        k = 1 - m / 0.55
        frown(p, cx, cy + ry * 0.4, 18 * k + 3, 8 * k + 2, 6.5, tilt=2 * math.sin(TAU * 5 * t))
    if 0.05 < t < 0.55:
        sweat(p, cx - 80 + 0 * m, cy - 40 + 10 * math.sin(TAU * 3 * t), 7)


def f_facepalm(p, i):
    t = i / N
    hit = kf(t, [(0, 0), (0.22, 0), (0.28, 1), (0.82, 1), (0.94, 0), (1, 0)])
    raise_ = kf(t, [(0, 0), (0.1, 0), (0.21, 1), (0.3, 1), (0.31, 0), (1, 0)])
    sq = -0.03 * hit - 0.05 * bump(t, 0.27, 0.4)
    rx, ry, cy = pose(sq, 0)
    cx = 150 + 3 * math.sin(TAU * 10 * t) * bump(t, 0.28, 0.45)
    p.rot = -3 * hit
    antenna(p, cx, cy, ry, cx + 60 + 14 * hit, cy - ry - 40 + 10 * hit, (2 * hit, 2 * hit, 2 * hit))
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx - rx + 14, cy + 22, cx - rx + 26, cy + 66, flip=-1)
    body_o(p, cx, cy, rx, ry)
    lid = 0.5 * hit
    for side in (-1, 1):
        ex = cx + side * 36
        eye(p, ex, cy - 14, 5, 6 * hit, lid=lid)
        brow(p, ex, cy - 47 + 3 * hit, 15, side * (-8 + 18 * hit), 3 * (1 - hit), 6)
    p.stroke([(cx - 12, cy + 32), (cx + 12, cy + 32)], 6.5, OUT)
    # sigh puff
    u = (t - 0.5) / 0.3
    if 0 < u < 1:
        for k in range(3):
            q = clamp01(u * 1.2 - k * 0.15)
            p.oell(cx - 30 - 26 * q - 6 * k, cy + 36 - 8 * q + 6 * k, (3 + 7 * q) * (1 - q * 0.4), (3 + 7 * q) * (1 - q * 0.4), DUST, ow=3)
    sx, sy = lerp(cx + rx - 12, cx + 54, hit), lerp(cy + 12, cy + 90, hit)
    rest = (cx + rx - 26, cy + 66)
    wind = (cx + rx + 22, cy - 8)
    face = (cx + 16, cy + 44)
    a = lerp(rest[0], wind[0], raise_), lerp(rest[1], wind[1], raise_)
    wx, wy = lerp(a[0], face[0], hit), lerp(a[1], face[1], hit)
    if hit < 0.02 and raise_ < 0.02:
        arm_mitt(p, sx, sy, wx, wy, flip=1)
    else:
        target = lerp(20, -8, hit)
        extra = target - math.degrees(math.atan2(wx - sx, -(wy - sy)))
        extra = (extra + 180) % 360 - 180
        arm_wave(p, sx, sy, wx, wy, flip=1, sc=lerp(0.9, 1.4, hit), extra=extra)
    # dust puff and impact lines
    u = (t - 0.27) / 0.22
    if 0 < u < 1:
        for k in range(5):
            a_ = math.radians(-165 + 36 * k)
            r_ = 26 + 30 * u
            rr = (7 + 8 * u) * (1 - u * 0.5)
            p.oell(cx + 16 + r_ * math.cos(a_), cy - 16 + r_ * math.sin(a_) * 0.8 - 20, rr, rr, DUST, ow=3)
    if 0 < (t - 0.27) / 0.1 < 1:
        for k in range(3):
            a_ = math.radians(-120 + 30 * k)
            ray(p, cx + 20 + 44 * math.cos(a_), cy - 10 + 44 * math.sin(a_), cx + 20 + 60 * math.cos(a_), cy - 10 + 60 * math.sin(a_), 3.5)


def f_blown(p, i):
    t = i / N
    up = kf(t, [(0, 0), (0.28, 0), (0.38, 1), (0.68, 1), (0.76, 0), (1, 0)])
    shock = kf(t, [(0, 0), (0.26, 0), (0.32, 1), (0.7, 1), (0.78, 0), (1, 0)])
    sq = 0.05 * bump(t, 0.28, 0.4) - 0.06 * bump(t, 0.72, 0.84)
    rx, ry, cy = pose2(sq, 0, bottom=282)
    cx = 160
    p.zoom, p.zoom_c = 0.88, (160, 282)
    dy = -34 * up + (2 * math.sin(TAU * 6 * t) * up)
    ycut = cy - ry * 0.5
    xc = rx * math.sqrt(1 - ((ycut - cy) / ry) ** 2)
    # arms
    for side in (-1, 1):
        wx = lerp(cx + side * (rx - 26), cx + side * (rx + 26), shock)
        wy = lerp(cy + 66, cy - 34, shock)
        arm_mitt(p, cx + side * (rx - 14), cy + 22, wx, wy, flip=side)
    feet(p, cx, cy, rx, ry)

    def bottom_fn(q):
        q.oell(cx, cy, rx, ry, BODY)
        q.ell(cx - rx * 0.65, cy + 22, 14, 9.5, CHEEK)
        q.ell(cx + rx * 0.65, cy + 22, 14, 9.5, CHEEK)

    split = up > 0.02
    if not split:
        ant(p, cx, cy, rx, ry, cx + 60, cy - ry - 34, 1.0, None, 1.0, 1, (0, 0, 0))
        body_o(p, cx, cy, rx, ry)
    else:
        p.clip([(cx - rx - 8, ycut), (cx + rx + 8, ycut), (cx + rx + 8, cy + ry + 8), (cx - rx - 8, cy + ry + 8)], bottom_fn)
        p.stroke([(cx - xc, ycut), (cx + xc, ycut)], 5, OUT)
        p.oell(cx, ycut, xc, 9 * min(1, up * 2), BAG, ow=0)
        ep = ellipse_pts(cx, ycut, xc, 9 * min(1, up * 2), 40)
        p.stroke(ep + [ep[0]], 5, OUT)
    # face (lower part of the head)
    for side in (-1, 1):
        ex = cx + side * 36
        eye(p, ex, cy - 14 + 4 * shock, 0, 0, rx=22 + 6 * shock, ry=27 + 8 * shock, pr=1 - 0.5 * shock)
        brow(p, ex, cy - 44 - 8 * shock, 15, side * 8 * (shock * 2 - 1) * 0 - side * 6 * (1 - shock), 4 * shock, 6)
    if shock > 0.3:
        mouth(p, cx, cy + 28, 14 + 3 * shock, 8 + 20 * shock, top=-3, tongue=0.4)
    else:
        smile(p, cx, cy + 20, 24, 12, 7)
    # burst of colour from the opening
    u = (t - 0.3) / 0.45
    if 0 < u < 1:
        if u < 0.35:
            R = 20 + 90 * u / 0.35
            p.group([burst_pts(cx, ycut - 14, R, R * 0.55, 10, 18 * u)], (255, 244, 160, 255), ow=OW)
        confetti(p, cx, ycut - 6, u, 18, 11, spread=135, grav=120, size=7, sector=(-160, -20))
        for k in range(6):
            a_ = math.radians(-150 + 24 * k)
            r_ = 30 + 90 * ease(u)
            col = CONF[k % 6]
            sparkle(p, cx + r_ * math.cos(a_), ycut - 6 + r_ * math.sin(a_) * 0.9, 9 * (1 - u) + 2, 15 * k)
    # cap (head top with the antenna)
    if not split:
        return
    ant(p, cx, cy + dy, rx, ry, cx + 60, cy - ry - 34 + dy, 1.0, None, 1.0, 1, (0, 0, 0))

    def cap_fn(q):
        q.oell(cx, cy + dy, rx, ry, BODY)
        q.ell(cx - rx * 0.59, cy - ry * 0.66 + dy, 16, 9, HILITE)
        q.ell(cx - rx * 0.31, cy - ry * 0.8 + dy, 5, 3, HILITE)

    p.clip([(cx - rx - 8, cy - ry - 10 + dy), (cx + rx + 8, cy - ry - 10 + dy), (cx + rx + 8, ycut + dy), (cx - rx - 8, ycut + dy)], cap_fn)
    p.stroke([(cx - xc, ycut + dy), (cx + xc, ycut + dy)], 5, OUT)


def f_dance(p, i):
    t = i / N
    ph = TAU * 2 * t
    sway = math.sin(ph)
    jump = kf(t, [(0, 0), (0.76, 0), (0.86, 1), (0.95, 0), (1, 0)])
    rx, ry, cy = pose2(0.04 * math.cos(2 * ph) + 0.05 * jump, 5 * abs(math.sin(ph)) + 16 * jump, bottom=280)
    cx = 160 + 16 * sway * (1 - jump)
    p.rot = 9 * sway * (1 - jump)
    p.rot_c = (160, 270)
    p.zoom, p.zoom_c = 0.82, (160, 282)
    antenna(p, cx, cy, ry, cx + 60 - 12 * sway, cy - ry - 40, (-3 * max(0, sway), -3 * max(0, -sway), 0))
    for side in (-1, 1):
        lift = 8 * max(0, math.sin(ph + (0 if side < 0 else math.pi)))
        p.oell(cx + side * 36, cy + ry - 6 - lift, 24, 14, BODY)
    body_o(p, cx, cy, rx, ry, cheek=CHEEK_DEEP)
    for side in (-1, 1):
        a = lerp(34 + 14 * math.sin(ph + (0 if side > 0 else math.pi)), 14, jump)
        sx, sy = cx + side * (rx - 12), cy + 8
        L = 54
        wx, wy = sx + side * L * math.sin(math.radians(a)), sy - L * math.cos(math.radians(a))
        arm_wave(p, sx, sy, wx, wy, flip=side, sc=0.62)
    for side in (-1, 1):
        ex = cx + side * 36
        eye_arc(p, ex, cy - 10, 19, 14, -1, 8.5)
    mouth(p, cx, cy + 16, 26, 20 + 6 * abs(math.sin(ph)), top=6, tongue=1, teeth=7)
    cols = [(255, 209, 102, 255), (255, 96, 140, 255), (124, 200, 255, 255), (150, 226, 120, 255)]
    for k in range(4):
        u = (t + k / 4) % 1
        side = 1 if k % 2 else -1
        x = 160 + side * (118 + 10 * math.sin(TAU * u * 2))
        y = 255 - 195 * u
        s = 1.0 * min(1, u * 8) * min(1, (1 - u) * 6)
        note(p, x, y, s * 1.25, cols[k])
    if jump > 0.3:
        sparkle(p, cx - 90, cy - 80, 14 * jump, 0)
        sparkle(p, cx + 92, cy - 90, 12 * jump, 20)


def f_angry(p, i):
    t = i / N
    L = kf(t, [(0, 0), (0.08, 0), (0.62, 1), (0.9, 1), (0.97, 0), (1, 0)])
    A = 0.6 + 3.2 * L
    rx, ry, cy = pose(0.0, 0)
    p.zoom, p.zoom_c = 0.84, (160, 282)
    cx = 160 + A * math.sin(TAU * 14 * t)
    p.rot = 1.2 * A * math.sin(TAU * 11 * t + 1)
    bx, by = cx + 64, cy - ry - 40
    antenna(p, cx, cy, ry, bx, by, (0, 0, 0))
    for side in (-1, 1):
        p.oell(cx + side * 36, cy + ry - 6 - 4 * max(0, math.sin(TAU * 7 * t + side)) * L, 24, 14, BODY)
    # fists raised and shaking
    for side in (-1, 1):
        wx = lerp(cx + side * (rx - 26), cx + side * (rx + 14), L) + 2 * L * math.sin(TAU * 12 * t + side)
        wy = lerp(cy + 66, cy - 14, L)
        arm_mitt(p, cx + side * (rx - 14), cy + 22, wx, wy, flip=side)
    p.oell(cx, cy, rx, ry, BODY)
    yline = cy + ry - (2 * ry + 12) * L
    pts = [(cx - rx - 10, yline + 4 * math.sin(TAU * 3 * t + 0)), ]
    for k in range(0, 25):
        x = cx - rx - 10 + (2 * rx + 20) * k / 24
        pts.append((x, yline + 5 * math.sin(k * 0.9 + TAU * 3 * t) * (1 if 0 < L < 1 else 0)))
    pts += [(cx + rx + 10, cy + ry + 12), (cx - rx - 10, cy + ry + 12)]
    if L > 0.002:
        p.clip(ellipse_pts(cx, cy, rx, ry, 72), lambda q: q.poly(pts, RED))
    hl = RED_HI if L > 0.86 else HILITE
    p.ell(cx - rx * 0.59, cy - ry * 0.66, 16, 9, hl)
    p.ell(cx - rx * 0.31, cy - ry * 0.8, 5, 3, hl)
    p.ell(cx - rx * 0.65, cy + 22, 14, 9.5, CHEEK_DEEP if L > 0.5 else CHEEK)
    p.ell(cx + rx * 0.65, cy + 22, 14, 9.5, CHEEK_DEEP if L > 0.5 else CHEEK)
    mad = clamp01(L * 1.6)
    for side in (-1, 1):
        ex = cx + side * 36
        eye(p, ex, cy - 14, -side * 3 * mad, 2, lid=0.42 * mad, tilt=-side * 8 * mad, pr=1 - 0.25 * mad)
        brow(p, ex, cy - 46 + 4 * mad, 19, -side * 22 * mad - side * 4, 0, 7)
    mouth(p, cx, cy + 30, 24, 8 + 6 * mad, top=-8 * mad, tongue=0, teeth=14)
    for dx in (-12, 0, 12):
        p.stroke([(cx + dx, cy + 22), (cx + dx, cy + 33)], 2.6, OUT)
    # steam from the antenna
    if L > 0.35:
        for k in range(3):
            u = (t * 3 + k / 3) % 1
            r = (5 + 9 * u) * min(1, L * 2)
            p.oell(bx + 6 * k - 8 + 8 * math.sin(TAU * u), by - 28 - 36 * u, r, r, STEAM, ow=3.5)
    if L > 0.6:
        s = (1 + 0.2 * math.sin(TAU * 4 * t)) * min(1, (L - 0.6) * 5)
        x, y = cx - 82, cy - 70
        for a in (45, 135, 225, 315):
            r_ = math.radians(a)
            pts2 = bow(x + 12 * s * math.cos(r_), y + 12 * s * math.sin(r_), 9 * s, 6 * s, 1)
            pts2 = [(x + (10 + 12 * u_) * s * math.cos(r_ + (u_ - 0.5) * 1.3), y + (10 + 12 * u_) * s * math.sin(r_ + (u_ - 0.5) * 1.3)) for u_ in [k / 8 for k in range(9)]]
            p.stroke(pts2, 11 * s, OUT)
        for a in (45, 135, 225, 315):
            r_ = math.radians(a)
            pts2 = [(x + (10 + 12 * u_) * s * math.cos(r_ + (u_ - 0.5) * 1.3), y + (10 + 12 * u_) * s * math.sin(r_ + (u_ - 0.5) * 1.3)) for u_ in [k / 8 for k in range(9)]]
            p.stroke(pts2, 5.5 * s, RED)


def f_shock(p, i):
    t = i / N
    ex_ = kf(t, [(0, 0), (0.2, 0), (0.3, 1), (0.78, 1), (0.92, 0), (1, 0)])
    hop = kf(t, [(0, 0), (0.12, 0), (0.2, 0), (0.3, 12), (0.45, 16), (0.6, 6), (0.7, 0), (1, 0)])
    sq = kf(t, [(0, 0), (0.12, -0.1), (0.22, 0.08), (0.45, 0.05), (0.7, -0.08), (0.78, 0.02), (1, 0)])
    rx, ry, cy = pose2(sq, hop, bottom=282)
    cx = 160
    p.zoom, p.zoom_c = 0.8, (160, 282)
    if ex_ > 0.2:
        for k in range(10):
            a = math.radians(36 * k + 6)
            r1 = 118 + 6 * math.sin(TAU * 6 * t + k)
            ray(p, cx + r1 * math.cos(a), cy - 10 + r1 * 0.9 * math.sin(a), cx + (r1 + 26 * ex_) * math.cos(a), cy - 10 + (r1 + 26 * ex_) * 0.9 * math.sin(a), 4)
    bx, by = lerp(cx + 62, cx + 30, ex_), cy - ry - 36 - 26 * ex_
    ant(p, cx, cy, rx, ry, bx, by, 1.0 + 0.35 * ex_, c_text("!", 30) if ex_ > 0.5 else None, 1.0)
    for side in (-1, 1):
        wx = lerp(cx + side * (rx - 26), cx + side * (rx + 34), ex_)
        wy = lerp(cy + 66, cy - 40, ex_)
        arm_mitt(p, cx + side * (rx - 14), cy + 22, wx, wy, flip=side)
    feet(p, cx, cy, rx, ry)
    body_o(p, cx, cy, rx, ry)
    for side in (-1, 1):
        ex = cx + side * 36
        eye(p, ex, cy - 14 - 2 * ex_, 0, 0, rx=22 + 8 * ex_, ry=27 + 10 * ex_, pr=1 - 0.55 * ex_)
        brow(p, ex, cy - 48 - 12 * ex_, 15, side * -6 * 0, 5 * ex_, 6)
    if ex_ > 0.1:
        mouth(p, cx, cy + 32, 12 + 8 * ex_, 10 + 20 * ex_, top=-3, tongue=0.4)
    else:
        smile(p, cx, cy + 20, 22, 10, 7)
    if ex_ > 0.5:
        for sd in (-1, 1):
            sweat(p, cx + sd * 112, cy - 50 + 6 * math.sin(TAU * 5 * t + sd), 8)


def f_think(p, i):
    t = i / N
    rx, ry, cy = pose(0.01 * math.sin(TAU * t), 0)
    cx = 150
    p.rot = -3 + 2 * math.sin(TAU * t)
    p.zoom, p.zoom_c = 0.88, (160, 275)
    # bubble state machine
    d1 = kf(t, [(0.02, 0), (0.06, 1)])
    d2 = kf(t, [(0.1, 0), (0.14, 1)])
    d3 = kf(t, [(0.18, 0), (0.22, 1)])
    qm = clamp01((t - 0.3) / 0.05) * (1 - clamp01((t - 0.5) / 0.05))
    bulb = clamp01((t - 0.58) / 0.06) * (1 - clamp01((t - 0.9) / 0.05))
    dots_on = 1 if (t < 0.28 or t > 0.93) else 0
    bx, by = cx + 68, cy - ry - 46
    if bulb > 0:
        ant(p, cx, cy, rx, ry, bx + 4, by + 2, 1.3, c_bulb, backout(bulb) if bulb < 1 else 1)
    elif qm > 0:
        ant(p, cx, cy, rx, ry, bx, by, 1.2, c_text("?", 30), backout(qm) if qm < 1 else 1)
    else:
        sc = [d1, d2, d3]
        p.cap(cx + 30, cy - ry + 12, bx, by + 14, 6, BODY)
        if dots_on > 0:
            p.oell(bx, by, 27, 23, BUBBLE)
            for j, dx in enumerate((-10, 0, 10)):
                s = sc[j] if t < 0.3 else 1
                p.ell(bx + dx, by, 4.5 * s, 4.5 * s, OUT)
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx - rx + 14, cy + 22, cx - rx + 26, cy + 66, flip=-1)
    body_o(p, cx, cy, rx, ry)
    aha = bulb > 0.3
    for side in (-1, 1):
        ex = cx + side * 36
        if aha:
            eye(p, ex, cy - 14, 3, -3, rx=23, ry=29, pr=1.15)
            brow(p, ex, cy - 50, 15, side * 8, 5, 6)
        else:
            eye(p, ex, cy - 14, -5, -8, lid=0.1)
    if not aha:
        brow(p, cx - 36, cy - 54, 15, -8, 5, 6)
        brow(p, cx + 36, cy - 42, 15, 8, 0, 6)
        pts = [(cx - 22 + 4 * k, cy + 36 + 2.5 * math.sin(k * 1.6)) for k in range(7)]
        p.stroke(pts, 5.5, OUT)
    else:
        mouth(p, cx, cy + 20, 22, 18, top=6, tongue=1, teeth=6)
    arm_mitt(p, cx + 50, cy + 90, cx + 22, cy + 54, flip=1)


def f_party(p, i):
    t = i / N
    e = max(bump(t, 0.18, 0.34), bump(t, 0.46, 0.62), 1.15 * bump(t, 0.74, 0.94))
    rx, ry, cy = pose2(0.02 * math.sin(TAU * 3 * t) + 0.03 * e, 3 * e, bottom=282)
    cx = 148
    p.zoom, p.zoom_c = 0.9, (160, 282)
    p.rot = 3 * math.sin(TAU * 2 * t)
    for k in range(12):
        u = (t + rnd(k) ) % 1
        x = 20 + 280 * rnd(k + 5)
        y = -10 + 300 * u
        ang = rnd(k + 9) * TAU + u * 8
        s = 5
        dx, dy = math.cos(ang) * s, math.sin(ang) * s
        p.group2([P_cap(IDT, x - dx, y - dy, x + dx, y + dy, 2.8)], CONF[k % 6], ow=2.2)
    antenna(p, cx, cy, ry, cx + 62, cy - ry - 38, (-3 * e, 0, -3 * e))
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx - rx + 14, cy + 22, cx - rx + 26, cy + 66, flip=-1)
    body_o(p, cx, cy, rx, ry, cheek=CHEEK_DEEP, cheek_s=1 + 0.5 * e)
    for side in (-1, 1):
        ex = cx + side * 36
        eye_arc(p, ex, cy - 10, 19, 14, -1, 8.5)
    # horn
    mx, my = cx + 12, cy + 30
    Ln = 8 + 70 * e
    if e > 0.05:
        tip = (mx + Ln * 0.94, my - Ln * 0.34)
        mid = ((mx + tip[0]) / 2, (my + tip[1]) / 2 + 6)
        path = [(mx, my), mid, tip]
        p.stroke(path, 19, OUT)
        p.stroke(path, 12, (255, 96, 140, 255))
        for k in range(1, 6):
            q = k / 6
            xx, yy = mx + (tip[0] - mx) * q, my + (tip[1] - my) * q + 6 * math.sin(math.pi * q)
            p.stroke([(xx - 2, yy - 5), (xx + 2, yy + 5)], 3.2, (255, 209, 102, 255))
        p.oell(tip[0], tip[1], 7 * min(1, e * 2), 7 * min(1, e * 2), (255, 209, 102, 255), ow=3.4)
        confetti(p, tip[0] + 8, tip[1], clamp01(((t - 0.18) % 0.28) / 0.28) if e > 0.2 else 0, 12, 31, spread=70, grav=100)
    else:
        p.oell(mx + 4, my, 8, 8, (255, 96, 140, 255), ow=3.4)
    arm_mitt(p, cx + rx - 34, cy + 92, cx + 34, cy + 48, flip=1)
    # hat
    hx, hy = cx - 34, cy - ry + 12 + 3 * e
    T = lambda pts: xf(pts, hx, hy, -14 + 3 * math.sin(TAU * 3 * t), 1.0)
    hat = [(-32, 0), (32, 0), (0, -84)]
    p.group2([lambda g: T([(-32 - g * 1.4, g), (32 + g * 1.4, g), (0, -84 - g * 2)])], (255, 96, 140, 255), ow=OW)
    p.clip(T(hat), lambda q: [q.stroke(T([(-40 + 18 * k, -3 - 14 * k + 5), (40 + 18 * k - 28, -3 - 14 * k - 6)]), 6, (255, 209, 102, 255)) for k in range(0, 5)])
    p.group2([lambda g: T(ellipse_pts(0, 3, 36 + g, 7 + g))], (255, 209, 102, 255), ow=OW * 0.8)
    p.oell(*T([(0, -84)])[0], 10, 10, (124, 200, 255, 255), ow=3.6)


def f_love(p, i):
    t = i / N
    beat = max(bump(t, 0.08, 0.2), bump(t, 0.3, 0.42), bump(t, 0.52, 0.64), 1.6 * bump(t, 0.76, 0.94))
    rx, ry, cy = pose(-0.02 * beat, 0)
    cy -= 6
    cx = 160 + 6 * math.sin(TAU * t)
    p.rot = 2.5 * math.sin(TAU * t)
    p.zoom, p.zoom_c = 0.9, (160, 285)
    antenna(p, cx, cy, ry, cx + 62, cy - ry - 38, (0, 0, 0))
    feet(p, cx, cy, rx, ry)
    body_o(p, cx, cy, rx, ry, cheek=CHEEK_DEEP, cheek_s=1.3)
    for side in (-1, 1):
        ex = cx + side * 36
        eye_arc(p, ex, cy - 10, 19, 13, -1, 8.5)
        brow(p, ex, cy - 44, 14, side * -8, 4, 6)
    smile(p, cx, cy + 14, 14, 8, 6.5)
    hs = 50 * (1 + 0.1 * beat) * 1.0
    hy = cy + 72
    p.group([heart_pts(cx, hy, hs)], HEART, ow=OW)
    p.ell(cx - hs * 0.48, hy - hs * 0.42, hs * 0.2, hs * 0.12, WHITE)
    p.ell(cx - hs * 0.22, hy - hs * 0.64, hs * 0.07, hs * 0.05, WHITE)
    for side in (-1, 1):
        arm_mitt(p, cx + side * (rx - 12), cy + 24, cx + side * (hs * 0.78), hy - 2 + 4 * beat, flip=side)
    for k in range(4):
        u = (t * 1.0 + k / 4) % 1
        x = cx + (-56 + 38 * k) + 8 * math.sin(TAU * u * 2 + k)
        y = cy - ry - 4 - 80 * u
        s = 10 * min(1, u * 6) * min(1, (1 - u) * 4 + 0.2)
        if s > 1:
            p.group([heart_pts(x, y, s)], HEART, ow=3)
    u = (t - 0.76) / 0.2
    if 0 < u < 1:
        for k in range(10):
            a_ = math.radians(-175 + 17.5 * k)
            r_ = 85 + 60 * ease(u)
            sz = 13 * (1 - 0.5 * u)
            p.group([heart_pts(cx + r_ * math.cos(a_) * 1.0, cy - 20 + r_ * math.sin(a_) * 0.9, sz)], HEART, ow=3)


def f_cool(p, i):
    t = i / N
    drop = backout(kf(t, [(0, 0), (0.06, 0), (0.2, 1)]))
    guns = kf(t, [(0, 0), (0.34, 0), (0.46, 1), (1, 1)])
    guns = guns * (1 - kf(t, [(0, 0), (0.92, 0), (1, 1)]))
    shoot = bump(t, 0.68, 0.8)
    rx, ry, cy = pose(0.01 * math.sin(TAU * t) - 0.02 * shoot, 0)
    cx = 160
    p.rot = -4 * guns + 3 * shoot
    p.zoom, p.zoom_c = 0.86, (160, 280)
    antenna(p, cx, cy, ry, cx + 62, cy - ry - 38, (0, 0, 0))
    feet(p, cx, cy, rx, ry)
    tips = []
    if guns > 0.02:
        for side in (-1, 1):
            gx = lerp(cx + side * (rx - 24), cx + side * (rx + 10), guns)
            gy = lerp(cy + 66, cy + 22, guns)
            tips.append(finger_gun(p, cx + side * (rx - 14), cy + 22, gx, gy, side, up=24 * shoot, sc=0.95))
    else:
        hang(p, cx, cy, rx)
    body_o(p, cx, cy, rx, ry)
    ey = cy - 14
    gy = lerp(ey - 110, ey, drop)
    if drop < 0.99 or True:
        for side in (-1, 1):
            if drop < 0.3:
                eye(p, cx + side * 36, ey, 0, 0)
    # sunglasses
    for side in (-1, 1):
        lx = cx + side * 36
        p.group2([P_rr(IDT, lx, gy, 54, 38, 16)], (34, 42, 62, 255), ow=OW)
        p.stroke([(lx - 18 * side, gy - 12), (lx - 6 * side, gy - 12)], 4, (200, 220, 255, 255))
    p.stroke([(cx - 10, gy - 4), (cx + 10, gy - 4)], 6, OUT)
    p.stroke([(cx - 62, gy - 4), (cx - 82, gy - 6)], 6, OUT)
    p.stroke([(cx + 62, gy - 4), (cx + 82, gy - 6)], 6, OUT)
    brow(p, cx - 36, gy - 30, 15, -5, 3, 6) if drop < 0.5 else None
    p.stroke(bow(cx + 3, cy + 22, 24, 9, 1, tilt=-6), 7, OUT)
    sp = bump(t, 0.24, 0.4)
    if sp > 0:
        sparkle(p, cx - 56, gy - 12, 18 * sp, 0)
    if shoot > 0:
        for tp in tips:
            sparkle(p, tp[0] + (12 if tp[0] > cx else -12), tp[1] - 8, 15 * shoot, 0)


def f_crylaugh(p, i):
    t = i / N
    roll = kf(t, [(0, 0), (0.12, 0), (0.26, 1.08), (0.32, 1), (0.8, 1), (0.92, 0), (1, 0)])
    m = max(bump(t, b - 0.02, b + 0.12) for b in (0.3, 0.42, 0.54, 0.66, 0.78)) if roll > 0.5 else 0
    rock = 6 * math.sin(TAU * 5 * t) * min(1, roll)
    ang = 84 * roll + rock
    rx, ry, cy = pose(0.0, 0)
    cx = 120 + 30 * roll
    h = math.sqrt((rx * math.sin(math.radians(ang))) ** 2 + (ry * math.cos(math.radians(ang))) ** 2)
    p.rot, p.rot_c = ang, (cx, cy)
    p.shift = (0, ry - h + 2 * abs(rock) * 0.3)
    antenna(p, cx, cy, ry, cx + 60, cy - ry - 36, (0, 0, 0))
    feet(p, cx, cy, rx, ry)
    body_o(p, cx, cy, rx, ry, cheek=CHEEK_DEEP, cheek_s=1.2)
    for side in (-1, 1):
        arm_mitt(p, cx + side * (rx - 14), cy + 18, cx + side * 46, cy + 46, flip=side)
    for side in (-1, 1):
        eye_arc(p, cx + side * 36, cy - 10, 20, 15, -1, 9.5, tilt=side * 3)
    mouth(p, cx, cy + 12, 34, 14 + 24 * max(m, 0.3), top=7, tongue=1, teeth=9)
    # tears fly in screen space
    if roll > 0.5:
        a = math.radians(ang)
        c, s = math.cos(a), math.sin(a)

        def sp(x, y):
            dx, dy = x - cx, y - cy
            return cx + dx * c - dy * s, cy + dx * s + dy * c + p.shift[1]

        for b in (0.3, 0.42, 0.54, 0.66, 0.78):
            u = (t - b) / 0.18
            if 0 <= u <= 1:
                for side in (-1, 1):
                    ex, ey = sp(cx + side * 40, cy - 22)
                    for k in range(2):
                        x = ex + (side * 20 - 20 + 26 * k) * u * 1.4 - 0
                        y = ey - 60 * u * (1 + 0.4 * k) + 150 * u * u
                        tear(p.over, x, y, 8 - 2 * k, 17 - 4 * k)


def f_nope(p, i):
    t = i / N
    shake = kf(t, [(0, 1), (0.22, 1), (0.3, 0), (0.88, 0), (0.95, 1), (1, 1)])
    away = kf(t, [(0, 0), (0.22, 0), (0.5, 1), (1, 1)])
    back = kf(t, [(0, 0), (0.58, 0), (0.88, 1), (1, 1)])
    p.zoom, p.zoom_c = 0.9, (160, 280)
    cx0 = 160 + 300 * away - 300 * back
    walking = (0.22 < t < 0.52) or (0.58 < t < 0.9)
    wob = math.sin(TAU * 9 * t) if walking else 0
    rx, ry, cy = pose(0.0, 4 * abs(wob))
    cx = cx0 + 8 * math.sin(TAU * 10 * t) * shake
    p.rot = 5 * wob + 3 * math.sin(TAU * 10 * t) * shake
    p.rot_c = (cx, 266)
    dirn = 1 if away > 0.01 and back < 0.5 else -1
    if t < 0.22 or t > 0.9:
        dirn = 0
    ant(p, cx, cy, rx, ry, cx + 64, cy - ry - 44, 1.25, c_x, 1.0)
    for side in (-1, 1):
        lift = 9 * max(0, math.sin(TAU * 9 * t + (0 if side < 0 else math.pi))) if walking else 0
        p.oell(cx + side * 36, cy + ry - 6 - lift, 24, 14, BODY)
    arm_mitt(p, cx - rx + 14, cy + 22, cx - rx + 26 + 6 * wob, cy + 66, flip=-1)
    body_o(p, cx, cy, rx, ry)
    for side in (-1, 1):
        ex = cx + side * 36
        if shake > 0.5:
            p.stroke(bow(ex, cy - 12, 17, 7, 1), 8, OUT)
        else:
            eye(p, ex, cy - 14, 7 * dirn, 0, lid=0.25)
        brow(p, ex, cy - 44, 16, side * -14 * (shake > 0.5) + side * -4, 0, 6.5)
    p.stroke(bow(cx, cy + 36, 14, 6, -1), 7, OUT)
    # stop hand
    wx, wy = cx + rx + 12 + 6 * math.sin(TAU * 10 * t) * shake, cy - 20
    sx, sy = cx + rx - 12, cy + 14
    arm_wave(p, sx, sy, wx, wy, flip=1, sc=0.8, extra=((6 + 10 * math.sin(TAU * 10 * t) - math.degrees(math.atan2(wx - sx, -(wy - sy))) + 180) % 360) - 180) if shake > 0.5 else arm_mitt(p, sx, sy, cx + rx - 26 - 6 * wob, cy + 66, flip=1)


def f_yes(p, i):
    t = i / N
    pump = max(bump(t, 0.1, 0.3), bump(t, 0.34, 0.54))
    big = bump(t, 0.62, 0.92)
    rx, ry, cy = pose2(0.05 * pump + 0.08 * big - 0.07 * bump(t, 0.56, 0.64), 10 * pump + 34 * big, bottom=284)
    cx = 160
    p.zoom, p.zoom_c = 0.84, (160, 284)
    ant(p, cx, cy, rx, ry, cx + 62, cy - ry - 40, 1.3, c_check, 1.0)
    for side in (-1, 1):
        p.oell(cx + side * 36, cy + ry - 6, 24, 14, BODY)
    left_up = max(big, 0.0)
    if left_up > 0.02:
        arm_fist(p, cx - rx + 14, cy + 8, cx - rx - 10, cy - 70 * left_up, 1.0)
    else:
        arm_mitt(p, cx - rx + 14, cy + 22, cx - rx + 26, cy + 66, flip=-1)
    body_o(p, cx, cy, rx, ry, cheek=CHEEK_DEEP, cheek_s=1.2)
    for side in (-1, 1):
        eye_arc(p, cx + side * 36, cy - 10, 19, 14, -1, 8.5)
        brow(p, cx + side * 36, cy - 46, 15, side * -10, 5, 6)
    mouth(p, cx, cy + 14, 28, 22, top=7, tongue=1, teeth=8)
    up = max(pump, big)
    wy = lerp(cy + 40, cy - 78, ease(up)) if up > 0 else cy + 66
    arm_fist(p, cx + rx - 14, cy + 8, cx + rx + 10, wy, 1.0) if up > 0.02 else arm_mitt(p, cx + rx - 14, cy + 22, cx + rx - 26, cy + 66, flip=1)
    if up > 0.4:
        sparkle(p, cx + rx + 48, wy - 30, 14 * up, 0)
        sparkle(p, cx + rx + 34, wy + 20, 8 * up, 20)
    if big > 0.3:
        confetti(p, cx, cy - ry - 6, clamp01((t - 0.62) / 0.3), 14, 17, spread=125, grav=90, size=6, sector=(-165, -15))


def f_popcorn(p, i):
    t = i / N
    rx, ry, cy = pose(0.02 * math.sin(TAU * 6 * t), 0)
    cx = 176
    catch = kf(t, [(0, 0), (0.66, 0), (0.74, 1), (0.84, 1), (0.9, 0), (1, 0)])
    chew = 0.5 + 0.5 * math.sin(TAU * 6 * t)
    puff = kf(t, [(0, 0), (0.86, 0), (0.9, 1), (0.97, 0), (1, 0)])
    p.rot = 4 * catch
    antenna(p, cx, cy, ry, cx + 62, cy - ry - 38, (0, 0, 0))
    feet(p, cx, cy, rx, ry)
    body_o(p, cx, cy, rx, ry, cheek_s=1 + 0.5 * puff)
    dart = 8 * math.tanh(4 * math.sin(TAU * 3 * t)) * (1 - catch)
    for side in (-1, 1):
        ex = cx + side * 36
        if puff > 0.5:
            eye_arc(p, ex, cy - 10, 19, 13, -1, 8.5)
        else:
            eye(p, ex, cy - 14, dart - 4 * catch, -6 * catch + 2, pr=1.0)
            brow(p, ex, cy - 46 - 4 * catch, 15, side * -6, 3 * catch, 6)
    if catch > 0.2:
        mouth(p, cx + 6, cy + 24, 15 + 8 * catch, 8 + 24 * catch, top=-2, tongue=0.5)
    else:
        mouth(p, cx + 6, cy + 24, 14, 3 + 12 * chew, top=3, tongue=0.4)
    # right hand feeds the mouth
    feed = 0.5 + 0.5 * math.sin(TAU * 3 * t - 1.2)
    wx, wy = lerp(cx + rx - 14, cx + 40, feed * (1 - catch)), lerp(cy + 66, cy + 40, feed * (1 - catch))
    arm_mitt(p, cx + rx - 14, cy + 22, wx, wy, flip=1)
    if feed > 0.6 and catch < 0.2:
        p.oell(wx - 6, wy - 16, 5, 5, CREAM, ow=2.6)
    # bucket (in front, left)
    bx, by = cx - 80, cy + 64
    T = lambda pts: pts
    bk = [(bx - 38, by - 40), (bx + 38, by - 40), (bx + 29, by + 40), (bx - 29, by + 40)]
    # popcorn heap
    for k, (dx, dy, r) in enumerate(((-26, -50, 15), (-6, -62, 17), (18, -54, 16), (34, -42, 12), (-36, -42, 12), (6, -48, 15))):
        p.oell(bx + dx, by + dy + 2 * math.sin(TAU * 2 * t + k), r, r, CREAM, ow=3.4)
        p.ell(bx + dx - 4, by + dy - 5, r * 0.25, r * 0.2, WHITE)
    p.group([bk], WHITE, ow=OW)
    p.clip(bk, lambda q: [q.poly([(bx - 38 + 19 * k * 2, by - 44), (bx - 38 + 19 * k * 2 + 19, by - 44), (bx - 29 + 14.5 * k * 2 + 14.5, by + 44), (bx - 29 + 14.5 * k * 2, by + 44)], (232, 60, 70, 255)) for k in range(0, 4)])
    p.stroke([(bx - 38, by - 40), (bx + 38, by - 40)], 5, OUT)
    arm_mitt(p, cx - 40, cy + 92, bx + 26, by - 2, flip=-1)
    # flying kernels
    for k in range(3):
        u = (t * 2 + k / 3) % 1
        if catch < 0.1 and u < 0.6:
            x = bx - 20 + 36 * k + 20 * u * (k - 1)
            y = by - 60 - 80 * u + 120 * u * u
            p.oell(x, y, 5, 5, CREAM, ow=2.6)
    uc = (t - 0.62) / 0.16
    if 0 < uc < 1:
        x = lerp(bx + 10, cx + 8, uc)
        y = lerp(by - 56, cy + 28, uc) - 150 * uc * (1 - uc)
        p.oell(x, y, 8, 8, CREAM, ow=3.0)
    if puff > 0.3:
        sparkle(p, cx + 70, cy - 40, 14 * puff, 0)


def f_sneaky(p, i):
    t = (i / N + 0.3) % 1
    cxs = kf(t, [(0, 440), (0.08, 440), (0.26, 262), (0.78, 262), (0.92, 440), (1, 440)])
    peek = clamp01((440 - cxs) / 178)
    rx, ry, cy = pose(0.0, 0)
    cx = cxs
    p.rot = -8 * peek
    p.rot_c = (cx, 266)
    ant(p, cx, cy, rx, ry, cx - 64, cy - ry - 40, 1.0, None, 1.0, -1)
    feet(p, cx, cy, rx, ry)
    body_o(p, cx, cy, rx, ry)
    look = 9 * math.tanh(4 * math.sin(TAU * 2 * (t - 0.28))) if 0.3 < t < 0.6 else (-9 if t <= 0.3 else 0)
    sly = kf(t, [(0, 0), (0.6, 0), (0.7, 1), (0.8, 1), (0.9, 0), (1, 0)])
    for side in (-1, 1):
        ex = cx + side * 36
        eye(p, ex, cy - 14, look - 4 * sly, 1, lid=0.2 + 0.2 * sly, tilt=-side * 4)
    brow(p, cx - 36, cy - 48 - 3 * sly, 16, -10 * sly - 6, 4 * sly, 6.5)
    brow(p, cx + 36, cy - 42, 16, 10, 0, 6.5)
    p.stroke(bow(cx - 6, cy + 26, 22, 7 + 4 * sly, 1, tilt=8 * sly), 7, OUT)
    hang(p, cx, cy, rx, right=False)


def f_shrug(p, i):
    t = i / N
    s1 = bump(t, 0.12, 0.42)
    s2 = 1.25 * bump(t, 0.5, 0.88)
    s = max(s1, s2)
    rx, ry, cy = pose(-0.05 * s, 0)
    cx = 160
    p.rot = -4 * s * (1 if s1 >= s2 else -1)
    p.zoom, p.zoom_c = 0.86, (160, 280)
    if s2 > 0.4:
        ant(p, cx, cy, rx, ry, cx + 64, cy - ry - 40, 1.2, c_text("?", 28), 1.0)
    else:
        antenna(p, cx, cy, ry, cx + 62, cy - ry - 36, (0, 0, 0))
    feet(p, cx, cy, rx, ry)
    for side in (-1, 1):
        sx, sy = cx + side * (rx - 14), cy + 20
        wx = lerp(cx + side * (rx - 26), cx + side * (rx + 22), min(s, 1))
        wy = lerp(cy + 66, cy - 4, min(s, 1))
        if s > 0.05:
            target = side * 24
            extra = target - math.degrees(math.atan2(wx - sx, -(wy - sy)))
            extra = (extra + 180) % 360 - 180
            arm_wave(p, sx, sy, wx, wy, flip=side, sc=0.8, extra=extra)
        else:
            arm_mitt(p, sx, sy, wx, wy, flip=side)
    body_o(p, cx, cy, rx, ry)
    for side in (-1, 1):
        ex = cx + side * 36
        eye(p, ex, cy - 14, 0, -4 * s2 - 2, lid=0.5)
        brow(p, ex, cy - 48 - 4 * s, 16, side * 12 * (0.4 + s), 3 * s, 6.5)
    p.stroke(bow(cx, cy + 34, 14, 5, -1, tilt=-5), 7, OUT)
    if s2 > 0.3:
        sweat(p, cx - 84, cy - 36, 8)


def f_bruh(p, i):
    t = i / N
    z = kf(t, [(0, 1), (0.8, 1.16), (0.9, 1.16), (1, 1)])
    p.zoom, p.zoom_c = z, (165, 125)
    rx, ry, cy = pose(0.0, 0)
    cx = 150
    ant(p, cx, cy, rx, ry, cx + 76, cy - ry - 42, 1.0, c_text("bruh", 25), 1.0, 1, bw=46, bh=27)
    feet(p, cx, cy, rx, ry)
    hang(p, cx, cy, rx)
    body_o(p, cx, cy, rx, ry)
    blink = 0.6 <= t < 0.7
    for side in (-1, 1):
        ex = cx + side * 36
        if blink:
            p.stroke([(ex - 18, cy - 8), (ex + 18, cy - 8)], 7, OUT)
        else:
            eye(p, ex, cy - 14, 0, 4, lid=0.48, pr=0.85)
        brow(p, ex, cy - 44, 16, 0, 0, 7)
    p.stroke([(cx - 14, cy + 34), (cx + 14, cy + 34)], 7, OUT)


def f_qex(p, i):
    t = (i / N + 0.06) % 1
    ph = int(t * 4) % 2        # 0 -> "?", 1 -> "!"
    u = (t * 4) % 1
    pop = backout(clamp01(u * 5))
    rx, ry, cy = pose(0.0, 0)
    if ph == 1:
        sq = 0.06 * bump(u, 0, 0.4) - 0.05 * bump(u, 0.4, 0.7)
        rx, ry, cy = pose2(sq, 14 * bump(u, 0, 0.5))
    cx = 160
    p.rot = -6 if ph == 0 else 0
    p.zoom, p.zoom_c = 0.92, (160, 275)
    ant(p, cx, cy, rx, ry, cx + 66, cy - ry - 42, 1.3, c_text("?" if ph == 0 else "!", 30), pop)
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx + rx - 14, cy + 22, cx + rx - 26, cy + 66, flip=1)
    arm_mitt(p, cx - rx + 14, cy + 18, cx - 42, cy - 52 + 4 * math.sin(TAU * 4 * t) * (1 - ph), flip=-1) if ph == 0 else arm_mitt(p, cx - rx + 14, cy + 22, cx - rx + 26, cy + 66, flip=-1)
    body_o(p, cx, cy, rx, ry)
    if ph == 0:
        eye(p, cx - 36, cy - 14, 4, -6, rx=17, ry=21)
        eye(p, cx + 36, cy - 14, 4, -6, rx=26, ry=33)
        brow(p, cx - 36, cy - 40, 15, -14, 0, 6)
        brow(p, cx + 36, cy - 56, 16, 14, 5, 6)
        p.stroke([(cx - 18 + 6 * k, cy + 34 + 4 * math.sin(k * 2)) for k in range(6)], 6, OUT)
    else:
        for side in (-1, 1):
            eye(p, cx + side * 36, cy - 14, 0, 0, rx=27, ry=34, pr=0.5)
            brow(p, cx + side * 36, cy - 56, 16, side * 6, 6, 6)
        mouth(p, cx, cy + 32, 13, 20, top=-3, tongue=0.4)
        sweat(p, cx - 86, cy - 40, 8)


def f_gg(p, i):
    t = i / N
    bow_ = kf(t, [(0, 0), (0.18, 0), (0.34, 1), (0.58, 1), (0.74, 0), (1, 0)])
    pres = kf(t, [(0, 0.4), (0.1, 1), (0.9, 1), (1, 0.4)])
    rx, ry, cy = pose(-0.04 * bow_, 0)
    cx = 128
    p.rot = 16 * bow_
    p.rot_c = (cx, 266)
    p.zoom, p.zoom_c = 0.93, (160, 270)
    ant(p, cx, cy, rx, ry, cx + 70, cy - ry - 42, 1.0, c_text("gg", 30), 1.0, 1, bw=40, bh=26)
    feet(p, cx, cy, rx, ry)
    arm_mitt(p, cx - rx + 14, cy + 22, cx - rx + 26, cy + 66, flip=-1)
    body_o(p, cx, cy, rx, ry)
    for side in (-1, 1):
        eye_arc(p, cx + side * 36, cy - 10 + 4 * bow_, 19, 13, -1, 8.5)
        brow(p, cx + side * 36, cy - 44, 14, side * -6, 4, 6)
    mouth(p, cx, cy + 16, 22, 16, top=6, tongue=1, teeth=6)
    sx, sy = cx + rx - 12, cy + 14
    ty = lerp(cy - 4, cy - 44, pres) + 3 * math.sin(TAU * 2 * t)
    tx = cx + rx + 8
    trophy(p, tx, ty, 1.4)
    arm_mitt(p, sx, sy, tx, ty + 14, flip=1)
    sp = bump(t, 0.8, 0.98)
    if sp > 0:
        sparkle(p, tx + 6, ty - 56, 16 * sp, 0)
        sparkle(p, tx + 42, ty - 26, 10 * sp, 20)


FRAMES = {
    "this_is_fine": f_fine, "melting": f_melt, "facepalm": f_facepalm, "mind_blown": f_blown,
    "dancing": f_dance, "angry": f_angry, "shocked": f_shock, "thinking": f_think,
    "party": f_party, "love": f_love, "cool": f_cool, "cry_laughing": f_crylaugh,
    "nope": f_nope, "yes": f_yes, "popcorn": f_popcorn, "sneaky": f_sneaky,
    "shrug": f_shrug, "bruh": f_bruh, "qex": f_qex, "gg": f_gg,
}
EMOJI = {
    "this_is_fine": "\U0001F525", "melting": "\U0001FAE0", "facepalm": "\U0001F926", "mind_blown": "\U0001F92F",
    "dancing": "\U0001F483", "angry": "\U0001F621", "shocked": "\U0001F631", "thinking": "\U0001F914",
    "party": "\U0001F973", "love": "\U0001F970", "cool": "\U0001F60E", "cry_laughing": "\U0001F923",
    "nope": "\U0001F645", "yes": "\U0001F64C", "popcorn": "\U0001F37F", "sneaky": "\U0001F60F",
    "shrug": "\U0001F937", "bruh": "\U0001F610", "qex": "\u2049\uFE0F", "gg": "\U0001F3C6",
}
KEYS = {
    "this_is_fine": [8, 21], "melting": [6, 21], "facepalm": [6, 17], "mind_blown": [11, 15],
    "dancing": [4, 25], "angry": [8, 22], "shocked": [7, 13], "thinking": [8, 24],
    "party": [9, 24], "love": [12, 24], "cool": [4, 21], "cry_laughing": [4, 15],
    "nope": [2, 27], "yes": [7, 24], "popcorn": [5, 23], "sneaky": [3, 12],
    "shrug": [6, 19], "bruh": [3, 25], "qex": [3, 11], "gg": [4, 13],
}
