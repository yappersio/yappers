"""Compile the original pixelTitle grid supplied on stdin; no downloaded font source."""
import json
import re
import sys
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.colorLib.builder import buildCOLR, buildCPAL

grid = json.load(sys.stdin)
names = {char: f"uni{ord(char):04X}" for char in grid}
builder = FontBuilder(1200, isTTF=True)
builder.setupGlyphOrder([".notdef", *names.values(), *(name + ".ink" for name in names.values())])
builder.setupCharacterMap({ord(char): name for char, name in names.items()})
glyphs, metrics = {}, {}

def outline(path, pen):
    # Cancel shared pixel edges, leaving real contours and open counters.
    edges = set()
    for x, y in re.findall(r"M(\d+) (\d+)h1v1h-1z", path):
        x, y = int(x), int(y)
        corners = [(x, y), (x + 1, y), (x + 1, y + 1), (x, y + 1)]
        for a, b in zip(corners, corners[1:] + corners[:1]):
            if (b, a) in edges:
                edges.remove((b, a))
            else:
                edges.add((a, b))
    point = lambda p: (p[0] * 100, (10 - p[1]) * 100)
    while edges:
        a, b = min(edges)
        start = a
        pen.moveTo(point(a))
        while True:
            edges.remove((a, b))
            pen.lineTo(point(b))
            if b == start:
                break
            choices = [end for begin, end in edges if begin == b]
            dx, dy = b[0] - a[0], b[1] - a[1]
            end = min(choices, key=lambda p: (
                -(dx * (p[1] - b[1]) - dy * (p[0] - b[0])), p))
            a, b = b, end
        pen.closePath()

for char, spec in {"": {"path": "", "width": 5}, **grid}.items():
    name = names.get(char, ".notdef")
    pen = TTGlyphPen(None)
    outline(spec["path"], pen)
    glyphs[name] = pen.glyph()
    left_bearing = min((int(x) * 100 for x in re.findall(r"M(\d+) ", spec["path"])), default=0)
    metrics[name] = ((4 if char == " " else 7) * 100, left_bearing)
for name in names.values():
    # Only the foreground layer owns outlines; the base carries cmap/metrics.
    glyphs[name + ".ink"] = glyphs[name]
    metrics[name + ".ink"] = metrics[name]
    glyphs[name] = TTGlyphPen(None).glyph()
builder.setupGlyf(glyphs)
builder.setupHorizontalMetrics(metrics)
builder.setupHorizontalHeader(ascent=1000, descent=-200)
builder.setupNameTable({"familyName": "Threshold Grid", "styleName": "Regular",
    "uniqueFontIdentifier": "Yappers-Threshold-Grid-1", "fullName": "Threshold Grid Regular",
    "psName": "ThresholdGrid-Regular", "version": "Version 1.0"})
builder.setupOS2(version=4, sTypoAscender=1000, sTypoDescender=-200, sTypoLineGap=0,
    usWinAscent=1000, usWinDescent=200, sxHeight=500, sCapHeight=700, fsSelection=0xC0)
builder.setupPost()
builder.setupMaxp()
# One foreground-colour layer avoids LCD colour fringes; it follows CSS text colour.
builder.font["COLR"] = buildCOLR({name: [(name + ".ink", 0xFFFF)] for name in names.values()})
builder.font["CPAL"] = buildCPAL([[(0, 0, 0, 1)]])
builder.font["head"].created = builder.font["head"].modified = 3876163200
builder.font.recalcTimestamp = False
builder.font.flavor = "woff2"
builder.save(sys.argv[1])
