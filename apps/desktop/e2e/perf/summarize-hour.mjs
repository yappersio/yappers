// Local numeric profiling report and interactive memory graph; no external assets or packages.
import { readFile, mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const desktop = path.resolve(here, '../..');
const paths = process.argv.slice(2);
if (!paths.length) throw new Error('Pass before and/or after report.json paths');
const reports = await Promise.all(paths.map(async (file) => JSON.parse(await readFile(file, 'utf8'))));
function slope(points) {
  if (points.length < 2) return null;
  const meanX = points.reduce((sum, p) => sum + p[0], 0) / points.length;
  const meanY = points.reduce((sum, p) => sum + p[1], 0) / points.length;
  const denominator = points.reduce((sum, p) => sum + (p[0] - meanX) ** 2, 0);
  return denominator ? points.reduce((sum, p) => sum + (p[0] - meanX) * (p[1] - meanY), 0) /
    denominator : null;
}
const summaries = reports.map((report) => {
  const rows = report.rows, first = rows[0], last = rows.at(-1);
  const warm = rows.filter((row) => row.elapsedMs >= 10 * 60000);
  return { label: report.label, sourceHash: report.sourceHash,
    completeHour: report.completed && report.realElapsedMs >= 3600000 && report.errors.length === 0,
    requestedMinutes: report.requestedMinutes, measuredMinutes: report.realElapsedMs / 60000,
    cycles: report.cycles, activePercent: report.activeMs / report.realElapsedMs * 100,
    samples: rows.length, errors: report.errors,
    retainedHeapFirstMiB: first.retained.JSHeapUsedSize / 1048576,
    retainedHeapLastMiB: last.retained.JSHeapUsedSize / 1048576,
    warmHeapSlopeMiBPerMinute: slope(warm.map((row) =>
      [row.elapsedMs / 60000, row.retained.JSHeapUsedSize / 1048576])),
    documentsFirst: first.dom.documents, documentsLast: last.dom.documents,
    nodesFirst: first.dom.nodes, nodesLast: last.dom.nodes,
    listenersFirst: first.dom.jsEventListeners, listenersLast: last.dom.jsEventListeners,
    checkpoint: report.profile.checkpoint, profile: report.profile };
});
const out = path.resolve(desktop, 'e2e/preview/out/hardening-2026-10-08/hour-summary');
await mkdir(out, { recursive: true });
await writeFile(path.join(out, 'summary.json'), JSON.stringify(summaries, null, 2) + '\n');
const payload = JSON.stringify(reports.map((report) => ({ label: report.label,
  completed: report.completed, rows: report.rows.map((row) => ({
    minutes: row.elapsedMs / 60000, heap: row.retained.JSHeapUsedSize / 1048576,
    rawHeap: row.raw.JSHeapUsedSize / 1048576, nodes: row.dom.nodes,
    listeners: row.dom.jsEventListeners, renderer: row.processes.rendererMb,
    gpu: row.processes.gpuMb, documents: row.dom.documents,
  })) }))).replaceAll('<', '\\u003c');
const html = `<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>UI memory session · 2026-10-08</title><style>
body{font:16px/1.5 system-ui;margin:0;padding:32px;background:#f5f7fa;color:#18273b}
main{max-width:1100px;margin:auto}h1{font-size:24px;margin:0 0 8px}p{margin:8px 0 20px}
select{font:inherit;padding:8px 12px;border:1px solid #8193ab;border-radius:8px;background:white}
svg{width:100%;height:auto;background:white;border:1px solid #aab7c8;border-radius:12px;margin-top:16px}
.axis{stroke:#52657d}.grid{stroke:#e1e7ee}.tick{font-size:13px;fill:#34475f}
#legend{display:flex;gap:24px;margin:12px 0}.dot{width:12px;height:12px;display:inline-block;margin-right:6px}
</style><main><h1>UI memory session · 2026-10-08</h1>
<p>Real elapsed time. Home / Sky light checkpoints; retained heap after native GC.
Warm-up includes code, fonts and scene caches. Partial sessions are explicitly labelled.</p>
<label for="metric">Metric </label><select id="metric">
<option value="heap">Retained JS heap (MiB)</option><option value="rawHeap">JS heap before GC (MiB)</option>
<option value="nodes">DOM nodes</option><option value="listeners">JS event listeners</option>
<option value="documents">Documents</option><option value="renderer">Renderer private WS (MiB)</option>
<option value="gpu">GPU private WS (MiB)</option></select><div id="legend"></div>
<svg viewBox="0 0 1100 520" role="img" aria-label="Measured memory session graph"></svg>
<p id="detail" aria-live="polite">Hover a point to inspect its exact value.</p></main><script>
const data=${payload};const colours=['#1761a9','#b44a20','#547c2d'];
const svg=document.querySelector('svg'),select=document.querySelector('select');
const element=(name,attrs,text)=>{const node=document.createElementNS('http://www.w3.org/2000/svg',name);
for(const [key,value]of Object.entries(attrs))node.setAttribute(key,value);if(text)node.textContent=text;
svg.append(node);return node;};
function draw(){svg.replaceChildren();const key=select.value;const all=data.flatMap(s=>s.rows);
const xmax=Math.max(60,...all.map(p=>p.minutes)),ymax=Math.max(1,...all.map(p=>p[key]))*1.1;
const x=v=>80+v/xmax*970,y=v=>450-v/ymax*390;
for(let i=0;i<=6;i++){const value=ymax*i/6;const py=y(value);
element('line',{x1:80,x2:1050,y1:py,y2:py,class:'grid'});
element('text',{x:72,y:py+4,'text-anchor':'end',class:'tick'},value.toFixed(ymax>1000?0:1));}
for(let i=0;i<=6;i++){const value=xmax*i/6;const px=x(value);
element('text',{x:px,y:474,'text-anchor':'middle',class:'tick'},value.toFixed(0));}
element('line',{x1:80,x2:1050,y1:450,y2:450,class:'axis'});
element('line',{x1:80,x2:80,y1:60,y2:450,class:'axis'});
element('text',{x:565,y:506,'text-anchor':'middle',class:'tick'},'Real elapsed minutes');
data.forEach((series,index)=>{const colour=colours[index%colours.length];
const d=series.rows.map((p,i)=>(i?'L':'M')+x(p.minutes)+','+y(p[key])).join(' ');
element('path',{d,fill:'none',stroke:colour,'stroke-width':2.5});
series.rows.forEach(p=>{const node=element('circle',{cx:x(p.minutes),cy:y(p[key]),r:3.5,fill:colour});
node.addEventListener('pointerenter',()=>document.querySelector('#detail').textContent=
series.label+': '+p.minutes.toFixed(2)+' minutes · '+select.selectedOptions[0].textContent+
' = '+p[key].toFixed(2));});});}
const legend=document.querySelector('#legend');data.forEach((series,i)=>{const item=document.createElement('span');
const dot=document.createElement('span');dot.className='dot';dot.style.background=colours[i%colours.length];
item.append(dot,series.label+(series.completed?' · complete':' · PARTIAL'));legend.append(item);});
select.addEventListener('change',draw);draw();
</script></html>`;
await writeFile(path.join(out, 'memory.html'), html);
console.log(JSON.stringify(summaries, null, 2));
