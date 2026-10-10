import { test } from 'node:test';
import assert from 'node:assert/strict';
import { linearFit, assessPlateau } from './plateau-summary.mjs';
import { summarizeHeap } from './memory-snapshot.mjs';

const rows = slope => Array.from({ length: 61 }, (_, minute) => ({
  elapsedMs: minute * 60000,
  retained: { JSHeapUsedSize: (15 + minute * slope) * 1048576 },
  processes: { rendererMb: 400 + minute * slope }, dom: { nodes: 2000, jsEventListeners: 2200 },
  heap: { detachedTotal: 2 }, inventory: { resources: {
    objectUrls: { active: 4 }, workers: { Worker: 1 }, audioContexts: { suspended: 1 },
  } },
}));

test('flat post-warm-up series passes; incomplete or sustained growth cannot pass', () => {
  assert.equal(assessPlateau(rows(0), true).accepted, true);
  assert.equal(assessPlateau(rows(0), false).accepted, false);
  assert.equal(assessPlateau(rows(0.1), true).accepted, false);
});
test('node/listener and resource growth fails even with stable memory totals', () => {
  for (const change of [row => row.dom.nodes++, row => row.dom.jsEventListeners++,
    row => row.inventory.resources.objectUrls.active++]) {
    const series = rows(0); series.forEach((row, index) => { for (let i = 0; i < index; i++) change(row); });
    assert.equal(assessPlateau(series, true).accepted, false);
  }
});
test('fit uses measured elapsed minutes and rejects a constant clock', () => {
  assert.equal(linearFit([[0, 2], [1, 5], [2, 8]]).slope, 3);
  assert.equal(linearFit([[0, 2], [0, 5], [0, 8]]), null);
});
test('heap summary counts native detachedness and maps without source-string heuristics', () => {
  const snapshot = { snapshot: { meta: { node_fields: ['type', 'name', 'id', 'self_size', 'detachedness'],
    node_types: [['object', 'native']] } }, strings: ['Map', '<img>', 'Detached <div>'],
    nodes: [0, 0, 1, 20, 0, 1, 1, 2, 40, 2, 1, 2, 3, 60, 0] };
  const summary = summarizeHeap(snapshot);
  assert.equal(summary.totalBytes, 120); assert.equal(summary.detachedTotal, 2);
  assert.deepEqual(summary.detachedKinds, { img: 1, div: 1 });
  assert.equal(summary.groups.Map.count, 1);
});
