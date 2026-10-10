"""Small standalone SVG chart using the installed ReportLab plotter; no downloads."""
import json
import math
from pathlib import Path
import sys

from reportlab.graphics.charts.lineplots import LinePlot
from reportlab.graphics.shapes import Drawing, String, Rect
from reportlab.graphics import renderSVG
from reportlab.lib import colors

destination = Path(sys.argv[1])
reports = [json.loads(Path(filename).read_text(encoding="utf-8")) for filename in sys.argv[2:]]
drawing = Drawing(1040, 700)
drawing.add(Rect(0, 0, 1040, 700, fillColor=colors.white, strokeColor=None))
drawing.add(String(42, 671, "Production React memory after full look/route warm-up", fontSize=18))
palette = [colors.HexColor("#2563eb"), colors.HexColor("#ea580c"), colors.HexColor("#059669")]
for index, report in enumerate(reports):
    drawing.add(String(42 + index * 300, 643, report["label"], fontSize=10, fillColor=palette[index % len(palette)]))
metrics = [
    ("Renderer private working set (MiB)", lambda row: row["processes"]["rendererMb"]),
    ("Retained V8 heap (MiB)", lambda row: row["retained"]["JSHeapUsedSize"] / 1048576),
    ("Native nodes at Home / Sky", lambda row: row["dom"]["nodes"]),
    ("JavaScript listeners at Home / Sky", lambda row: row["dom"]["jsEventListeners"]),
]
for panel, (title, read) in enumerate(metrics):
    left = 66 + (panel % 2) * 516
    bottom = 378 - (panel // 2) * 306
    drawing.add(String(left, bottom + 224, title, fontSize=12))
    plot = LinePlot()
    plot.x, plot.y, plot.width, plot.height = left, bottom, 420, 190
    plot.data = [tuple((row["elapsedMs"] / 60000, read(row)) for row in report["rows"]) for report in reports]
    plot.joinedLines = 1
    for index in range(len(reports)):
        plot.lines[index].strokeColor = palette[index % len(palette)]
        plot.lines[index].strokeWidth = 1.4
    values = [read(row) for report in reports for row in report["rows"]]
    spread = max(max(values) - min(values), max(values) * .02, 1)
    plot.yValueAxis.valueMin = max(0, min(values) - spread * .1)
    plot.yValueAxis.valueMax = max(values) + spread * .1
    plot.xValueAxis.valueMin, plot.xValueAxis.valueMax = 0, math.ceil(max(report["realElapsedMs"] / 60000 for report in reports))
    plot.xValueAxis.valueSteps = list(range(0, 61, 10))
    plot.xValueAxis.labels.fontSize = plot.yValueAxis.labels.fontSize = 8
    drawing.add(plot)
    drawing.add(String(left + 145, bottom - 34, "Minutes after warm-up", fontSize=9))
destination.parent.mkdir(parents=True, exist_ok=True)
renderSVG.drawToFile(drawing, str(destination))
print(destination)
