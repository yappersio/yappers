// Isolates native image ownership from React, application caches and portal effects.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const argument = (key, fallback) => {
  const index = process.argv.indexOf(key);
  return index < 0 ? fallback : process.argv[index + 1];
};
const origin = `http://127.0.0.1:${argument('--port', '5189')}/image-source-release`;
const out = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../preview/out',
  argument('--out', 'memory-2026-10-10/image-lifecycle'));
const browser = await chromium.launch({ channel: 'msedge', headless: true });
try {
  const page = await browser.newPage();
  await page.route(origin, route => route.fulfill({ contentType: 'text/html',
    body: '<!doctype html><title>Owned image release diagnostic</title>' }));
  const client = await page.context().newCDPSession(page);
  await page.goto(origin);
  await page.evaluate(async () => {
    window.imageReleaseRefs = [];
    for (const phase of ['decode', 'fixed-decode', 'load', 'fixed-load', 'empty-src']) {
      for (let index = 0; index < 20; index++) {
        const image = new Image();
        if (phase.startsWith('fixed')) { image.width = 32; image.height = 32; }
        const url = URL.createObjectURL(new Blob([
          '<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" fill="blue"/></svg>',
        ], { type: 'image/svg+xml' }));
        const loaded = phase.endsWith('load') ? new Promise((resolve, reject) => {
          image.onload = resolve; image.onerror = reject;
        }) : null;
        image.src = url;
        if (loaded) { await loaded; image.onload = null; image.onerror = null; }
        else await image.decode();
        window.imageReleaseRefs.push({ phase, ref: new WeakRef(image) });
        if (phase === 'empty-src') image.src = '';
        else image.removeAttribute('src');
        URL.revokeObjectURL(url);
      }
    }
  });
  await page.waitForTimeout(1000);
  await client.send('HeapProfiler.collectGarbage');
  await client.send('HeapProfiler.collectGarbage');
  const groups = await page.evaluate(() => {
    const result = {};
    for (const { phase, ref } of window.imageReleaseRefs) {
      const group = result[phase] ??= { made: 0, alive: 0 };
      group.made++; group.alive += Number(!!ref.deref());
    }
    return result;
  });
  await mkdir(out, { recursive: true });
  await writeFile(path.join(out, 'report.json'), JSON.stringify(groups, null, 2) + '\n');
  console.log(JSON.stringify(groups));
} finally { await browser.close(); }
