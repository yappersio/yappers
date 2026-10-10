import { test } from 'node:test';
import assert from 'node:assert/strict';
import { installMemoryResourceCounters } from './memory-resources.mjs';

test('pending draw counters drain on completion, cancellation and decode failure', async () => {
  const names = ['window', 'URL', 'HTMLCanvasElement', 'HTMLImageElement'];
  const saved = names.map(name => Object.getOwnPropertyDescriptor(globalThis, name));
  let resolveDecode, rejectDecode, resolveBitmap, nextIdle = 0;
  const callbacks = new Map();
  Object.assign(globalThis, {
    URL: { createObjectURL: () => 'blob:test', revokeObjectURL() {} },
    HTMLImageElement: class {
      decode() { return new Promise((resolve, reject) => { resolveDecode = resolve; rejectDecode = reject; }); }
    },
    HTMLCanvasElement: class { getContext() { return {}; } },
    window: {
      requestAnimationFrame() { return 1; }, cancelAnimationFrame() {},
      setInterval() { return 1; }, clearInterval() {},
      requestIdleCallback(callback) { const id = ++nextIdle; callbacks.set(id, callback); return id; },
      cancelIdleCallback(id) { callbacks.delete(id); },
      createImageBitmap() { return new Promise(resolve => { resolveBitmap = resolve; }); },
    },
  });
  try {
    installMemoryResourceCounters();
    const read = () => window.__HUB_MEMORY_RESOURCES__.read().pendingDrawWork;
    const image = new HTMLImageElement(), decoding = image.decode();
    assert.equal(read().imageDecodes, 1);
    resolveDecode(); await decoding; assert.equal(read().imageDecodes, 0);
    const failed = image.decode(); rejectDecode(new Error('decode failed'));
    await assert.rejects(failed, /decode failed/); assert.equal(read().imageDecodes, 0);
    const creating = window.createImageBitmap(); assert.equal(read().imageBitmaps, 1);
    resolveBitmap({ width: 1, height: 1, close() {} });
    const bitmap = await creating; assert.equal(read().imageBitmaps, 0); bitmap.close();
    const idle = window.requestIdleCallback(() => {}); assert.equal(read().idleCallbacks, 1);
    callbacks.get(idle)({ timeRemaining: () => 50 }); assert.equal(read().idleCallbacks, 0);
    const cancelled = window.requestIdleCallback(() => {});
    window.cancelIdleCallback(cancelled);
    assert.deepEqual(read(), { imageDecodes: 0, imageBitmaps: 0, idleCallbacks: 0 });
  } finally {
    names.forEach((name, index) => saved[index] ? Object.defineProperty(globalThis, name, saved[index]) : delete globalThis[name]);
  }
});
