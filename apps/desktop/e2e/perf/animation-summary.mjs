// From apps/desktop, node e2e/perf/animation-summary.mjs base after
// Each trace has paired User Timing marks. Only aggregate their windows,
// excluding setup, viewport changes and navigation between the fixtures.
import { readFileSync as read, readdirSync, writeFileSync } from "node:fs";
import { gunzipSync } from "node:zlib";
import { fileURLToPath } from "node:url";
const base = "../../target/perf/";
const sum = values => values.reduce((a,b) => a + b, 0);
const round = n => +n.toFixed(1);
const quant = (ms, q) => ms[Math.ceil(ms.length*q)-1];

export function summarize(label) {
  if (!/^[\w-]+$/.test(label)) throw Error("Invalid run label");
  const folder = base + label + "/";
  const rows = [];
  for (const file of readdirSync(folder).filter(f=>f.endsWith("cpu.json"))) {
    const {look,scale,cpu,results} = JSON.parse(read(folder+file));
    const events = JSON.parse(gunzipSync(read(folder+file.replace(/\.json$/, ".trace.json.gz")))).traceEvents;
    for (const {name, frames, animations, css, resources, layers} of results) {
      const mark = events.find(e => e.name === "audit:"+name);
      const end = events.find(e=>e.name === "end:"+name);
      if (!mark || !end) throw Error("Missing mark " + file + name);
      const window = events.filter(e=> e.ts >= mark.ts && e.ts < end.ts);
      const main = window.filter(e=>e.pid === mark.pid && e.tid === mark.tid);
      const matches = (key, source=main)=>source.filter(e=>e.name===key);
      const time = (key, source)=>round(sum(matches(key,source).map(e=>e.dur || 0))/1000);
      const layout = matches("Layout");
      // A layout nested inside script is a proxy for forced layout. Browser
      // work outside the script interval is counted separately in layout.
      const script = main.filter(e=>["FunctionCall","EvaluateScript","RunMicrotasks","FireAnimationFrame","EventDispatch","TimerFire"].includes(e.name));
      const forced = layout.filter(l=>l.args.beginData?.stackTrace?.length || script.some(s=>l.ts>=s.ts && l.ts < s.ts+s.dur));
      const style = matches("UpdateLayoutTree");
      const counts = key => sum(frames.map(f=>f[key]||0));
      const ms = frames.map(f=>f.ms).filter(t=>t!==undefined).sort((a,b)=>a-b);
      const unsupported = new Set(matches("Animation",window).flatMap(e=>e.args.data?.unsupportedProperties || []));
      const properties = animations.flatMap(([, , frames]) =>
        (Array.isArray(frames) ? frames : [frames]).flatMap(frame => Object.keys(frame ?? {})));
      const effects = new Set([...css.map(entry=>entry[2]), ...properties]
        .filter(property=>/filter|mask|shadow|clip-?path/i.test(property)));
      const scripts = resources.filter(([kind])=>kind==="script");
      const images = resources.filter(([kind])=>kind==="img");
      const sinceInput = key => {
        const event = main.find(e => e.name === "hub:switch:" + key);
        return event ? round((event.ts - mark.ts) / 1000) : null;
      };
      const row = {look,scale,cpu,name,n:ms.length,p50:quant(ms,.5),p95:quant(ms,.95),max:ms.at(-1),
        long:ms.filter(t=>t>16.7).length,slow:ms.filter(t=>t>33).length,
        readyMs:sinceInput("ready"),settledMs:sinceInput("settled"),
        first:ms.length ? frames[0].ms : 0,
        dropped:matches("DroppedFrame",window).length,layout:layout.length,forced:forced.length,
        layoutMs:time("Layout"),style:style.length,styleMs:time("UpdateLayoutTree"),
        elements:sum(style.map(e=>e.args.elementCount||0)),maxElements:Math.max(0,...style.map(e=>e.args.elementCount||0)),
        paint:time("Paint"),layerize:time("Layerize"),prepaint:time("PrePaint"),raster:time("RasterTask",window),commitMs:time("Commit"),
        js:time("FunctionCall"),commits:counts("commits"),renders:counts("renders"),
        ro:counts("ResizeObserver"),io:counts("IntersectionObserver"),loops:counts("loops"),
        fonts:counts("fontLoads"),decode:matches("Decode Image",window).length,decodeMs:time("Decode Image",window),
        resources:resources.length,scripts:scripts.length,images:images.length,fetch:resources.filter(([kind])=>kind==="fetch").length,
        peakRenders:Math.max(...frames.map(f=>f.renders||0)),firstRenders:frames[0].renders||0,
        peakCreated:Math.max(0,...layers.map(l=>l[0])),peakRemoved:Math.max(0,...layers.map(l=>l[1])),
        effects:[...effects].join("|"),unsupported:[...unsupported].join("|"),
        created:sum(layers.map(l=>l[0])),removed:sum(layers.map(l=>l[1])),
        idleMax:round(Math.max(0,...matches("FireIdleCallback").map(e=>e.dur||0))/1000),failures:matches("Animation",window).filter(e=>e.args.data?.compositeFailed).length };
      rows.push(row);
    }
  }
  if (!rows.length) throw Error("Empty run " + label);
  writeFileSync(base+label+".csv", [Object.keys(rows[0]).join(","),
    ...rows.map(r=>Object.values(r).join(","))].join("\n")+"\n");
  return rows;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) compare(process.argv.slice(2).map(summarize));

function compare([before, after]) {
  if (!before || !after) return;
  const table = ["# Frame times by look and action", "",
    "Each cell shows p50 and p95 in ms, then the counts above 16.7 and 33 ms and the sample size.",
    "The four profiles use 1× and 2× device scale at normal and 4× throttled CPU.", ""];
  const key = r => [r.look,r.name,r.scale,r.cpu].join("/");
  const later = new Map(after.map(row=>[key(row),row]));
  const cell = r => [round(r.p50),round(r.p95),r.long,r.slow,r.n].join(" / ");
  for (const cpu of [1,4]) for (const scale of [1,2]) {
    table.push("## "+scale+"× device scale · "+cpu+"× CPU", "",
      "| Look | Animation | Before | After |", "|---|---|---|---|");
    for (const row of before.filter(r=>r.cpu === cpu && r.scale === scale)) {
      const match = later.get(key(row));
      if (!match) throw Error("Missing " + key(row));
      table.push(["",row.look,row.name,cell(row),cell(match),""].join(" | ").trim());
    }
    table.push("");
  }
  writeFileSync(base+"comparison.md",table.join("\n"));
}
