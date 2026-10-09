// Actual installed producer/release paths on an owned blank page; no application source patch.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
const argument = (key, fallback) => {
  const index = process.argv.indexOf(key);
  return index < 0 ? fallback : process.argv[index + 1];
};
const origin = `http://127.0.0.1:${argument('--port', '5175')}/`;
const out = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../preview/out',
  argument('--out', 'hardening-2026-10-08/image-release-canary'));
await mkdir(out, { recursive: true });
const browser = await chromium.launch({ channel: 'msedge', headless: true });
const context = await browser.newContext();
const page = await context.newPage(), errors = [];
page.on('pageerror', (error) => errors.push(error.message));
await page.route(origin, (route) => route.fulfill({
  contentType: 'text/html', body: '<!doctype html><title>Owned image release canary</title>' }));
const client = await context.newCDPSession(page);
await client.send('HeapProfiler.enable');
const samples = [];
async function sample(name) {
  await page.waitForTimeout(100);
  await client.send('HeapProfiler.collectGarbage');
  await client.send('HeapProfiler.collectGarbage');
  const [counts, dom] = await Promise.all([page.evaluate(() => {
    const groups = {};
    for (const entry of window.__IMAGE_RELEASE__.weak) {
      const group = groups[entry.phase] ??= { created: 0, alive: 0, aliveWithSrc: 0,
        aliveWithSrcset: 0, aliveWithSizes: 0 };
      group.created++;
      const image = entry.ref.deref();
      if (!image) continue;
      group.alive++;
      group.aliveWithSrc += Number(image.hasAttribute('src'));
      group.aliveWithSrcset += Number(image.hasAttribute('srcset'));
      group.aliveWithSizes += Number(image.hasAttribute('sizes'));
    }
    return groups;
  }), client.send('Memory.getDOMCounters')]);
  samples.push({ name, groups: counts, dom });
}
try {
  await page.goto(origin);
  await page.evaluate(() => {
    const ImageFactory = window.Image;
    window.__IMAGE_RELEASE__ = { phase: 'setup', weak: [] };
    // Returns the original native element; the wrapper records only WeakRefs and a canary label.
    function ObservedImage(...args) {
      const image = new ImageFactory(...args);
      image.setAttribute('data-release-canary', window.__IMAGE_RELEASE__.phase);
      window.__IMAGE_RELEASE__.weak.push({ phase: window.__IMAGE_RELEASE__.phase, ref: new WeakRef(image) });
      return image;
    }
    ObservedImage.prototype = ImageFactory.prototype;
    window.Image = ObservedImage;
  });
  for (const phase of ['decoder-svg', 'decoder-avif', 'raster-svg']) {
    await page.evaluate(async (phase) => {
      window.__IMAGE_RELEASE__.phase = phase;
      const decoder = await import('/src/shared/ui/art/artworkDecoder.ts');
      const raster = await import('/src/shared/ui/art/artRaster.ts');
      for (let index = 0; index < 20; index++) {
        const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" fill="blue"/></svg>`;
        if (phase === 'raster-svg') {
          const bitmap = await raster.rasterizeSvg(svg, 32, 32);
          bitmap.close();
        } else {
          const url = phase === 'decoder-avif' ? '/src/assets/backdrops/shared/generative-17.avif' :
            URL.createObjectURL(new Blob([svg], { type: 'image/svg+xml' }));
          const owner = await decoder.decodeArtworkSource(url);
          owner.release();
          if (phase !== 'decoder-avif') URL.revokeObjectURL(url);
        }
      }
    }, phase);
    await sample(phase);
  }
  const chunks = [], handle = (event) => chunks.push(event.chunk);
  client.on('HeapProfiler.addHeapSnapshotChunk', handle);
  try { await client.send('HeapProfiler.takeHeapSnapshot', { reportProgress: false }); }
  finally { client.off('HeapProfiler.addHeapSnapshotChunk', handle); }
  await writeFile(path.join(out, 'released-images.heapsnapshot'), chunks.join(''));
  await writeFile(path.join(out, 'report.json'), JSON.stringify({
    source: argument('--source-hash', 'unspecified'), actualProducers: ['decodeArtworkSource/release', 'rasterizeSvg/bitmap.close'],
    perPhase: 20, samples, errors, scope: 'Owned blank browser page only; no hour or application instance mutated.',
    retainedInstrumentation: 'Only WeakRefs and numeric metadata; no strong image/bitmap references.'
  }, null, 2) + '\n');
  console.log(JSON.stringify({ samples, errors }));
} finally { await context.close(); await browser.close(); }
