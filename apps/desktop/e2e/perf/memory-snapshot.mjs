import { writeFile } from 'node:fs/promises';

export function summarizeHeap(snapshot) {
  const fields = snapshot.snapshot.meta.node_fields, stride = fields.length;
  const name = fields.indexOf('name'), size = fields.indexOf('self_size');
  const detached = fields.indexOf('detachedness'), type = fields.indexOf('type');
  const types = snapshot.snapshot.meta.node_types[type], groups = {}, detachedKinds = {};
  let totalBytes = 0, detachedTotal = 0;
  for (let offset = 0; offset < snapshot.nodes.length; offset += stride) {
    const label = snapshot.strings[snapshot.nodes[offset + name]];
    const bytes = snapshot.nodes[offset + size]; totalBytes += bytes;
    const kind = types[snapshot.nodes[offset + type]];
    const key = ['string', 'concatenated string', 'sliced string'].includes(kind) ? '(string)' :
      kind === 'code' ? '(compiled code)' : label;
    const group = groups[key] ??= { count: 0, bytes: 0 };
    group.count++; group.bytes += bytes;
    if ((detached >= 0 && snapshot.nodes[offset + detached] === 2) || label.startsWith('Detached ')) {
      detachedTotal++;
      const tag = /^<(\w+)/.exec(label.replace(/^Detached /, ''))?.[1] ?? label;
      detachedKinds[tag] = (detachedKinds[tag] ?? 0) + 1;
    }
  }
  return { totalBytes, detachedTotal, detachedKinds, groups };
}

export async function captureHeap(client, filename) {
  const chunks = [], receive = event => chunks.push(event.chunk);
  client.on('HeapProfiler.addHeapSnapshotChunk', receive);
  try {
    await client.send('HeapProfiler.takeHeapSnapshot', { reportProgress: false, captureNumericValue: false });
  } finally { client.off('HeapProfiler.addHeapSnapshotChunk', receive); }
  const serialized = chunks.join('');
  if (filename) await writeFile(filename, serialized);
  return summarizeHeap(JSON.parse(serialized));
}

/** Inspect stable roots; release every remote function/object reference before the heap sample. */
export async function listenerInventory(client) {
  const result = {}, handles = new Set();
  try {
    for (const expression of ['window', 'document', 'document.documentElement', 'document.getElementById("root")']) {
      const remote = await client.send('Runtime.evaluate', { expression, objectGroup: 'soak-listeners' });
      if (!remote.result.objectId) continue;
      const { listeners } = await client.send('DOMDebugger.getEventListeners', {
        objectId: remote.result.objectId, depth: 1,
      });
      result[expression] = listeners.map(listener => {
        for (const object of [listener.handler, listener.originalHandler]) {
          if (object?.objectId) handles.add(object.objectId);
        }
        return { type: listener.type, capture: listener.useCapture, passive: listener.passive,
          once: listener.once, scriptId: listener.scriptId, line: listener.lineNumber + 1,
          column: listener.columnNumber, handler: listener.handler?.description?.slice(0, 100) };
      });
    }
  } finally {
    for (const objectId of handles) await client.send('Runtime.releaseObject', { objectId });
    await client.send('Runtime.releaseObjectGroup', { objectGroup: 'soak-listeners' });
  }
  return result;
}
