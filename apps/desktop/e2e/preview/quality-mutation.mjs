// Browser proof that the quality gate rejects the defects this pass repaired.
import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { previewIds } from './index.mjs';
import { probeQuality } from './quality-page.mjs';
import { assessQuality } from './quality-rules.mjs';

const port = Number(process.argv[2] ?? 5174);
const out = path.join(path.dirname(fileURLToPath(import.meta.url)), 'out', 'quality-mutations');
const voice = `/spaces/${previewIds.space('tokyo')}/channels/${previewIds.channel('tokyo', 'lounge')}`;
const mutations = [
  { name: 'pixel-status', look: 'pixel-dark', state: 'voice', route: voice,
    css: '.hub-exp-pixel .hub-scope-voice-stage-bar.hub-part-status > span {' +
      'background:rgba(255,255,255,.92)!important}', rule: 'TEXT-CONTRAST' },
  { name: 'sky-reading', look: 'sky-light', state: 'home', route: '/home',
    css: '.hub-exp-sky .hub-scope-home-hero.hub-part-content {background:transparent!important}',
    rule: 'READING-BACKING' },
  { name: 'sky-square-underlay', look: 'sky-light', state: 'voice', route: voice,
    css: '.hub-exp-sky main > .hub-part-stage-header {background:white!important}',
    rule: 'PAINT-OWNER' },
  { name: 'phantom-column', look: 'sky-light', state: 'voice', route: voice,
    css: 'main[data-scope="shell"] {grid-template-columns:1fr 290px!important}',
    rule: 'STAGE-GRID' },
  { name: 'unbalanced-four', look: 'lens-light', state: 'voice', scenario: 'mockup-lens-voice',
    css: '.hub-exp-lens .hub-scope-voice-stage .hub-part-tiles {' +
      'display:flex!important;max-inline-size:none!important;flex-wrap:wrap!important}',
    rule: 'VOICE-BALANCE' },
];
await mkdir(out, { recursive: true });
const browser = await chromium.launch({
  executablePath: 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe', headless: true,
});
const results = [];
try {
  for (const mutation of mutations) {
    const context = await browser.newContext({ viewport: { width: 1060, height: 720 } });
    try {
      const page = await context.newPage();
      const url = new URL(`http://127.0.0.1:${port}/`);
      const params = { scenario: mutation.scenario ?? (mutation.state === 'voice' ?
        'voice-connected' : 'default'), look: mutation.look, run: 'none' };
      if (mutation.route) params.route = mutation.route;
      url.search = new URLSearchParams(params);
      await page.goto(url.href);
      await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
      await page.evaluate(() => window.__HUB_PREVIEW__.ready);
      await page.waitForTimeout(1500);
      const sample = () => page.evaluate(probeQuality, mutation);
      const clean = assessQuality(await sample());
      assert.equal(clean.length, 0, `${mutation.name}: current UI must pass first`);
      const style = await page.addStyleTag({ content: mutation.css });
      const rejected = assessQuality(await sample());
      assert.ok(rejected.some((issue) => issue.rule === mutation.rule), mutation.name);
      await page.screenshot({ path: path.join(out, `${mutation.name}-rejected.png`) });
      await style.evaluate((node) => node.remove());
      const restored = assessQuality(await sample());
      assert.equal(restored.length, 0, `${mutation.name}: restored UI must pass`);
      await page.screenshot({ path: path.join(out, `${mutation.name}-restored.png`) });
      results.push({ name: mutation.name, pass: true, rejected });
      console.log(`ok ${mutation.name}: ${mutation.rule} rejected; restored PASS`);
    } finally {
      await context.close();
    }
  }
} finally {
  await browser.close();
  await writeFile(path.join(out, 'results.json'), JSON.stringify(results, null, 2) + '\n');
}
