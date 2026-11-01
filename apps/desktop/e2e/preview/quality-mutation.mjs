// Browser proof that the quality gate rejects the defects this pass repaired.
import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { previewIds } from './index.mjs';
import { probeQuality } from './quality-page.mjs';
import { collectMessageRhythm } from './message-rhythm-audit.mjs';
import { assessQuality } from './quality-rules.mjs';

const port = Number(process.argv[2] ?? 5174);
const out = path.join(path.dirname(fileURLToPath(import.meta.url)), 'out',
  process.argv[4] ?? 'quality-mutations');
const voice = `/spaces/${previewIds.space('tokyo')}/channels/${previewIds.channel('tokyo', 'lounge')}`;
const mutations = [
  { name: 'message-gap', look: 'terminal-dark', state: 'chat', scenario: 'mockup-terminal-chat',
    css: '.hub-scope-message-group.hub-part-rows {margin-top:var(--hub-space-6)!important}',
    rule: 'MESSAGE-RHYTHM' },
  { name: 'message-avatar', look: 'terminal-dark', state: 'chat', scenario: 'mockup-terminal-chat',
    css: '.hub-scope-message-group.hub-part-author-open > .hub-scope-avatar {' +
      'inline-size:var(--hub-space-16)!important}', rule: 'MESSAGE-RHYTHM' },
  { name: 'horizon-near-hit', look: 'horizon-dark', state: 'voice', route: voice,
    css: '.hub-exp-horizon .hub-scope-switcher.hub-part-entry[data-arc]:not([data-far]) button {' +
      'pointer-events:none!important}', rule: 'CONTROL-HIT' },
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
  const selected = mutations.filter(item => !process.argv[3] || item.name === process.argv[3]);
  for (const mutation of selected) {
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
      const sample = async () => ({ ...await page.evaluate(probeQuality, mutation),
        messageRhythm: await page.evaluate(collectMessageRhythm) });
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
      let passiveFar = null;
      if (mutation.name === 'horizon-near-hit') {
        const first = page.locator('[data-scope="switcher"][data-part="entry"][data-arc] button').first();
        const film = page.getByRole('button', { name: /Film Club/ }).first();
        passiveFar = await film.evaluate((node) => ({
          far: node.closest('[data-arc]')?.hasAttribute('data-far') === true,
          pointer: getComputedStyle(node).pointerEvents,
        }));
        assert.equal(passiveFar.far, true);
        assert.equal(passiveFar.pointer, 'none');
        await first.focus();
        for (let step = 0; step < 3; step += 1) await page.keyboard.press('ArrowRight');
        await page.waitForTimeout(900);
        passiveFar.keyboard = await film.evaluate((node) => ({
          focused: document.activeElement === node,
          far: node.closest('[data-arc]')?.hasAttribute('data-far') === true,
          pointer: getComputedStyle(node).pointerEvents,
        }));
        assert.equal(passiveFar.keyboard.focused, true);
        assert.equal(passiveFar.keyboard.far, false);
        assert.equal(passiveFar.keyboard.pointer, 'auto');
        await page.screenshot({ path: path.join(out, `${mutation.name}-far-keyboard.png`) });
      }
      results.push({ name: mutation.name, pass: true, rejected, passiveFar });
      console.log(`ok ${mutation.name}: ${mutation.rule} rejected; restored PASS`);
    } finally {
      await context.close();
    }
  }
} finally {
  await browser.close();
  await writeFile(path.join(out, 'results.json'), JSON.stringify(results, null, 2) + '\n');
}
