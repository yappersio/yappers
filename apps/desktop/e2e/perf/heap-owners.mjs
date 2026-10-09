// Pure saved-snapshot analysis. Samples strong retainers; no browser or source mutation.
import { readFile, writeFile } from 'node:fs/promises';
const filename = process.argv[2];
if (!filename) throw new Error('A saved .heapsnapshot path is required');
const snapshot = JSON.parse(await readFile(filename, 'utf8'));
const meta = snapshot.snapshot.meta, nf = meta.node_fields, ef = meta.edge_fields;
const ns = nf.length, es = ef.length, nodes = snapshot.nodes, edges = snapshot.edges, strings = snapshot.strings;
const nt = nf.indexOf('type'), nn = nf.indexOf('name'), ni = nf.indexOf('id'), nz = nf.indexOf('self_size');
const ne = nf.indexOf('edge_count'), nd = nf.indexOf('detachedness');
const et = ef.indexOf('type'), en = ef.indexOf('name_or_index'), eto = ef.indexOf('to_node');
const count = nodes.length / ns, first = new Uint32Array(count + 1), reverseCounts = new Uint32Array(count);
const type = (n) => meta.node_types[0][nodes[n * ns + nt]];
const name = (n) => strings[nodes[n * ns + nn]];
const edgeType = (e) => meta.edge_types[0][edges[e + et]];
const edgeName = (e) => ['element', 'hidden'].includes(edgeType(e)) ? `[${edges[e + en]}]` :
  String(strings[edges[e + en]]).slice(0, 100);
for (let n = 0, e = 0; n < count; n++) {
  first[n] = e;
  e += nodes[n * ns + ne] * es;
}
first[count] = edges.length;
for (let e = 0; e < edges.length; e += es) reverseCounts[edges[e + eto] / ns]++;
const start = new Uint32Array(count + 1);
for (let n = 0; n < count; n++) start[n + 1] = start[n] + reverseCounts[n];
const fill = start.slice(0, count), owners = new Uint32Array(start[count]), links = new Uint32Array(start[count]);
for (let n = 0; n < count; n++) for (let e = first[n]; e < first[n + 1]; e += es) {
  const slot = fill[edges[e + eto] / ns]++;
  owners[slot] = n; links[slot] = e;
}
function describe(n) { return { id: nodes[n * ns + ni], type: type(n), name: name(n).slice(0, 160) }; }
// One breadth-first walk from the synthetic root yields shortest strong ownership paths.
// This avoids native DOM sibling cycles exhausting a reverse walk before a real owner is found.
const rootedParent = new Int32Array(count).fill(-1), rootedEdge = new Int32Array(count).fill(-1);
const rootedQueue = new Uint32Array(count);
let rootedTail = 1;
rootedQueue[0] = 0;
rootedParent[0] = 0;
for (let head = 0; head < rootedTail; head++) {
  const current = rootedQueue[head];
  for (let edge = first[current]; edge < first[current + 1]; edge += es) {
    if (edgeType(edge) === 'weak') continue;
    const child = edges[edge + eto] / ns;
    if (rootedParent[child] !== -1) continue;
    rootedParent[child] = current; rootedEdge[child] = edge;
    rootedQueue[rootedTail++] = child;
  }
}
function strongPath(target) {
  if (rootedParent[target] !== -1) {
    const path = [];
    let current = target;
    while (current !== 0 && path.length < 100) {
      const owner = rootedParent[current], edge = rootedEdge[current];
      path.push({ owner: describe(owner), edge: edgeName(edge), edgeType: edgeType(edge), child: describe(current) });
      current = owner;
    }
    return { complete: current === 0, path: path.reverse() };
  }
  const queue = [target], parent = new Map([[target, null]]);
  let root = null;
  for (let at = 0; at < queue.length && at < 12000; at++) {
    const current = queue[at];
    if (current === 0) { root = current; break; }
    const candidates = [];
    for (let slot = start[current]; slot < start[current + 1]; slot++) {
      const from = owners[slot], edge = links[slot];
      if (edgeType(edge) === 'weak' || parent.has(from)) continue;
      candidates.push({ from, edge });
    }
    candidates.sort((a, b) => Number(edgeType(b.edge) === 'property') - Number(edgeType(a.edge) === 'property'));
    for (const candidate of candidates) {
      parent.set(candidate.from, { child: current, edge: candidate.edge });
      queue.push(candidate.from);
    }
  }
  if (root === null) return { complete: false, explored: Math.min(queue.length, 12000), immediate:
    [...Array(start[target + 1] - start[target]).keys()].slice(0, 20).map((offset) => {
      const slot = start[target] + offset;
      return { edge: edgeName(links[slot]), edgeType: edgeType(links[slot]), owner: describe(owners[slot]) };
    }) };
  const path = [];
  let current = root;
  while (current !== target && path.length < 100) {
    const next = parent.get(current);
    if (!next) break;
    path.push({ owner: describe(current), edge: edgeName(next.edge), edgeType: edgeType(next.edge),
      child: describe(next.child) });
    current = next.child;
  }
  return { complete: current === target, path };
}
const detached = {}, selected = { img: [], canvas: [] }, allocation = {};
let totalBytes = 0, detachedTotal = 0;
for (let n = 0; n < count; n++) {
  const label = name(n), size = nodes[n * ns + nz];
  totalBytes += size;
  if (['PerformanceMeasure', 'PerformanceMark', 'HTMLImageElement', 'HTMLCanvasElement'].includes(label)) {
    const group = allocation[label] ??= { count: 0, bytes: 0 };
    group.count++; group.bytes += size;
  }
  if (!(nd >= 0 && nodes[n * ns + nd] === 2) && !label.startsWith('Detached ')) continue;
  detachedTotal++;
  const clean = label.replace(/^Detached /, ''), tag = /^<(\w+)/u.exec(clean)?.[1] ?? clean.split(' ')[0];
  detached[tag] = (detached[tag] ?? 0) + 1;
  if ((tag === 'img' || /HTMLImageElement/u.test(tag)) && selected.img.length < 8) selected.img.push(n);
  if ((tag === 'canvas' || /HTMLCanvasElement/u.test(tag)) && selected.canvas.length < 8) selected.canvas.push(n);
}
const samples = Object.fromEntries(Object.entries(selected).map(([kind, indexes]) => [kind,
  indexes.map((n) => ({ node: describe(n), retainers: strongPath(n) }))]));
const report = { totalBytes, detachedTotal, detached, allocation, samples,
  method: 'Shortest strong root path from one full saved-snapshot graph walk, weak edges excluded; reverse fallback bounded12000nodes when no strong root path exists. A chain identifies ownership, not unbounded growth.' };
await writeFile(filename + '.owners.json', JSON.stringify(report, null, 2) + '\n');
console.log(JSON.stringify({ totalBytes, detachedTotal, detached, allocation, samples }));
