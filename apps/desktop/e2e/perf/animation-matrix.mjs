// From apps/desktop after three alternating runs of each revision:
// node e2e/perf/animation-matrix.mjs base fix [first-repetition]
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { summarize } from "./animation-summary.mjs";

const root = "../../target/perf/";
const [before = "base", after = "fix", first = "1"] = process.argv.slice(2);
assert.match(first, /^[1-9]\d*$/);
const repeat = [0, 1, 2].map(offset => Number(first) + offset);
const key = r => [r.look, r.scale, r.cpu, r.name].join("/");
const order = (a, b) => a - b;
const median = values => {
  const s = [...values].sort(order);
  const i = Math.floor(s.length / 2);
  return s.length % 2 ? s[i] : (s[i - 1] + s[i]) / 2;
};
const fmt = n => String(Math.round(n * 10) / 10);
const spread = values => {
  if (values.some(v => !Number.isFinite(v))) return "—";
  const [lo, mid, hi] = [...values].sort(order);
  return fmt(mid) + " [" + fmt(lo) + "–" + fmt(hi) + "]";
};

function load(label) {
  const rows = summarize(label);
  const indexed = new Map(rows.map(r => [key(r), r]));
  assert.equal(rows.length, 640, label);
  assert.equal(indexed.size, rows.length, label);
  const profiles = new Set();
  for (const r of rows) {
    const file = r.look + "-" + r.scale + "dpr-" + r.cpu + "cpu.json";
    if (profiles.has(file)) continue;
    profiles.add(file);
    const data = JSON.parse(readFileSync(root + label + "/" + file));
    assert.equal(data.results.length, 16);
    for (const { name, frames } of data.results) {
      const row = indexed.get(key({ ...r, name }));
      const intervals = frames.slice(0, -1).map(f => f.ms);
      assert.ok(intervals.length >= 5 && intervals.every(Number.isFinite));
      assert.equal(intervals.length, row.n);
      row.intervals = intervals;
    }
  }
  assert.equal(profiles.size, 40);
  console.log(label, indexed.size, "windows");
  return indexed;
}

const runs = repeat.map(i => [load(before + i), load(after + i)]);
const cases = [...runs[0][0].values()];
for (const pair of runs) for (const run of pair) for (const row of cases) assert.ok(run.has(key(row)));
const headers = (title, columns) => [
  "", "## " + title, "", "| " + columns.join(" | ") + " |", "|" + "---|".repeat(columns.length),
];
const line = cells => "| " + cells.join(" | ") + " |";
const paired = (samples, field) => [0, 1].map(side => spread(samples.map(pair => pair[side][field]))).join(" → ");
const fields = ["p50", "p95", "max", "long", "slow", "n"];
const columns = ["p50 ms", "p95 ms", "Worst ms", ">16.7 ms", ">33 ms", "Intervals"];
const note = "Cells show median [minimum–maximum] of three runs. The arrow goes from baseline to branch.";
const table = ["# Per-look frame measurements", "", note];
const numbers = Object.keys(cases[0]).filter(k =>
  !["cpu", "scale", "intervals"].includes(k) && (typeof cases[0][k] === "number" || cases[0][k] === null));
const csv = [["look", "scale", "cpu", "action", "revision",
  ...numbers.flatMap(k => [k + "Median", k + "Min", k + "Max"])].join(",")];
for (const cpu of [1, 4]) for (const scale of [1, 2]) {
  table.push(...headers(scale + "× scale · " + cpu + "× CPU", ["Look", "Action", ...columns]));
  for (const r of cases.filter(row => row.cpu === cpu && row.scale === scale)) {
    const samples = runs.map(pair => pair.map(run => run.get(key(r))));
    table.push(line([r.look, r.name, ...fields.map(k => paired(samples, k))]));
    for (const [index, revision] of [before, after].entries()) {
      const values = numbers.flatMap(k => {
        const observations = samples.map(pair => pair[index][k]);
        if (!observations.every(Number.isFinite)) return ["", "", ""];
        const [lo, mid, hi] = observations.sort(order);
        return [mid, lo, hi];
      });
      csv.push([r.look, scale, cpu, r.name, revision, ...values].join(","));
    }
  }
}
writeFileSync(root + "by-look.md", table.join("\n") + "\n");
writeFileSync(root + "medians.csv", csv.join("\n") + "\n");

// Pool only within a single repetition, never across the three runs.
// Each action has one window per look and scale. Median window peaks
// expose single-frame stalls hidden by a p95 of 16.7 ms.
function group(rows) {
  const ms = rows.flatMap(r => r.intervals).sort(order);
  const quant = p => ms[Math.ceil(p * ms.length) - 1];
  const result = { n: ms.length, p50: quant(.5), p95: quant(.95),
    long: ms.filter(x => x > 16.7).length, slow: ms.filter(x => x > 33).length };
  for (const k of numbers) {
    if (k in result) continue;
    const values = rows.map(r => r[k]);
    result[k] = values.every(Number.isFinite) ? median(values) : null;
  }
  result.slowPct = 100 * result.slow / result.n;
  return result;
}
const report = ["# Chromium animation comparison", "", note, "",
  "Each action pools ten looks and both device scales within one repetition. Peak is the median of the 20 individual window maxima. Work columns are medians across those same windows. Long-frame counts include refresh jitter. A dash means the metric was unavailable in at least one window.",
  "", "[Per-look results](by-look.md) · [All diagnostics with spread](medians.csv)"];
const grouped = {};
const names = [...new Set(cases.map(r => r.name)), "all"];
for (const cpu of [1, 4]) {
  const groups = grouped[cpu] = {};
  for (const name of names) {
    groups[name] = runs.map(pair => pair.map(run => group([...run.values()].filter(
      r => r.cpu === cpu && (name === "all" || r.name === name)))));
  }
  const section = (title, keys, labels) => {
    report.push(...headers(cpu + "× CPU · " + title, ["Action", ...labels]));
    for (const name of names) {
      report.push(line([name, ...keys.map(k => paired(groups[name], k))]));
    }
  };
  section("Frames", [...fields, "slowPct"], [...columns.map(c => c === "Worst ms" ? "Peak ms" : c), "% >33 ms"]);
  section("Work", ["forced", "layoutMs", "styleMs", "elements", "renders", "paint", "raster"],
    ["Forced layouts", "Layout ms", "Style ms", "Style visits", "React renders", "Paint ms", "Raster ms"]);
  section("Resources", ["scripts", "decode", "fonts", "ro", "io", "created", "removed"],
    ["Scripts", "Image decodes", "Font events", "Resize callbacks", "Intersection callbacks", "Layers added", "Layers removed"]);
  report.push("", "Look input to ready in ms was " + paired(groups.look, "readyMs") +
    ". Input to settled was " + paired(groups.look, "settledMs") + " ms.");
}
writeFileSync(root + "comparison-linux.md", report.join("\n") + "\n");
writeFileSync(root + "groups.json", JSON.stringify(grouped, null, 2) + "\n");
