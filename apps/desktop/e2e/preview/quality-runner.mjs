import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { previewIds } from './index.mjs';
import { probeQuality } from './quality-page.mjs';
import { collectMessageRhythm } from './message-rhythm-audit.mjs';
import { assessQuality } from './quality-rules.mjs';

export const QUALITY_LOOKS = ['sky-light', 'sky-dark', 'night-dark', 'lens-light', 'lens-dark',
  'horizon-dark', 'pixel-light', 'pixel-dark', 'relay-dark', 'terminal-dark'];
export const QUALITY_STATES = ['chat', 'voice', 'messages', 'home', 'settings', 'empty'];
const here = path.dirname(fileURLToPath(import.meta.url));
const channel = (name) => `/spaces/${previewIds.space('tokyo')}/channels/${previewIds.channel('tokyo', name)}`;
const routes = { chat: channel('general'), voice: channel('lounge'),
  messages: `/messages/classic/${previewIds.account('aiko')}`, home: '/home',
  settings: '/settings/contribution', empty: '/spaces' };

function captureAnchor() {
  const form = document.querySelector('[data-scope="settings-contribution"][data-part="form"]');
  const page = document.querySelector('[data-scope="settings-page"][data-part="root"]');
  if (!form || !page) throw new Error('Missing contribution form/page anchor');
  const origin = page.getBoundingClientRect(), box = form.getBoundingClientRect();
  return { x: box.x - origin.x, y: box.y - origin.y };
}

async function checkSaveFeedback(page, metrics) {
  const input = page.getByRole('spinbutton').first();
  await input.scrollIntoViewIfNeeded();
  const value = await input.inputValue();
  await input.fill(String(Number(value.replace(',', '.')) + 0.25));
  await input.press('Tab');
  const button = page.locator('[data-scope="settings-page"][data-part="actions"] button[type="submit"]');
  await button.scrollIntoViewIfNeeded();
  const before = await page.evaluate(captureAnchor);
  await button.click();
  await page.locator('[data-scope="toast"][data-part="root"]').first().waitFor({ state: 'visible' });
  const after = await page.evaluate(captureAnchor);
  metrics.shifts.push({ target: 'Contribution form after save', dx: after.x - before.x, dy: after.y - before.y });
  const outcome = page.locator('[data-scope="toast"][data-part="root"]').filter({ visible: true });
  // A successful write needs a visible outcome; scrolling to an offscreen success is not sufficient.
  if (await outcome.count() === 0) metrics.missing.push('Visible save outcome');
}

export async function runQuality(browser, options) {
  const selected = options.look === 'all' || options.look === null ? QUALITY_LOOKS.filter((look) =>
    options.experiences.includes(look.split('-')[0])) : [options.look];
  if (selected.some((look) => !QUALITY_LOOKS.includes(look))) throw new Error('Unknown quality look');
  const out = path.join(here, 'out', options.out);
  const reference = options.mode === 'reference' ? await Promise.all([
    import('./reference-page.mjs'), import('./reference-rules.mjs'),
  ]) : null;
  const referenceDir = path.resolve(here, '../../../../docs/design/references/ui-2026-10-07');
  await mkdir(out, { recursive: true });
  const rows = [];
  const jobs = [];
  for (const look of selected) for (const locale of options.locales) {
    for (const viewport of options.viewports) for (const state of options.states) {
      jobs.push({ look, locale, viewport, state });
    }
  }
  async function capture({ look, locale, viewport, state }) {
      if (!QUALITY_STATES.includes(state)) throw new Error(`Quality mode does not support ${state}`);
      const name = `${look}--${locale}--${viewport.width}x${viewport.height}--${state}`;
      const context = await browser.newContext({ viewport, locale: locale === 'tr' ? 'tr-TR' : 'en-US',
        colorScheme: look.endsWith('-light') ? 'light' : 'dark', deviceScaleFactor: options.scale });
      const page = await context.newPage();
      page.setDefaultTimeout(15000);
      page.setDefaultNavigationTimeout(60000);
      const errors = [];
      page.on('pageerror', (error) => errors.push(error.message));
      const row = { name, look, locale, viewport, state, errors, issues: [], metrics: null };
      try {
        const url = new URL(`http://127.0.0.1:${options.port}/`);
        url.search = new URLSearchParams({ scenario: state === 'empty' ? 'empty' :
          state === 'voice' ? 'voice-connected' : 'default', look, locale, quality: 'full',
          route: routes[state], run: 'none' }).toString();
        await page.goto(url.href, { waitUntil: 'domcontentloaded' });
        await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
        await page.evaluate(() => window.__HUB_PREVIEW__.ready);
        await page.waitForTimeout(reference ? 2500 : 1000);
        if (reference) {
          await page.evaluate(reference[0].normalizeReferenceFrame);
          await page.waitForTimeout(100);
        } else {
          await page.evaluate(() => window.__HUB_PREVIEW__.freeze());
        }
        row.metrics = await page.evaluate(probeQuality, { state, look });
        row.metrics.messageRhythm = await page.evaluate(collectMessageRhythm);
        if (state === 'settings') {
          await checkSaveFeedback(page, row.metrics);
        }
        row.issues = assessQuality(row.metrics);
        if (reference) {
          row.reference = await page.evaluate(reference[0].probeReference, { state, look });
          const expected = await reference[1].readReference(referenceDir, look, state);
          row.issues.push(...reference[1].compareReference(row.reference, expected));
        }
      } catch (error) {
        row.issues.push({ rule: 'RUNTIME', target: state, detail: error.message });
      } finally {
        if (errors.length) row.issues.push({ rule: 'PAGE-ERROR', target: state, detail: errors.join('; ') });
        await page.screenshot({ path: path.join(out, `${name}.png`), animations: 'disabled' })
          .catch((error) => row.issues.push({ rule: 'SCREENSHOT', target: state, detail: error.message }));
        await context.close();
      }
      row.pass = row.issues.length === 0;
      rows.push(row);
      await writeFile(path.join(out, `${name}.json`), JSON.stringify(row, null, 2) + '\n');
      console.log(`${row.pass ? 'ok ' : 'OUT'} ${name}: ${row.issues.length} issues`);
  }
  // Contexts share no store, storage or UI. Two workers keep capture bounded on desktop GPUs.
  async function worker() {
    while (jobs.length) await capture(jobs.shift());
  }
  await Promise.all([worker(), worker()]);
  rows.sort((first, second) => first.name.localeCompare(second.name));
  const report = { mode: options.mode, gateVersion: 1, pass: rows.every((row) => row.pass),
    states: rows.length, passed: rows.filter((row) => row.pass).length,
    coverage: { looks: selected, locales: options.locales, viewports: options.viewports }, rows };
  await writeFile(path.join(out, 'report.json'), JSON.stringify(report, null, 2) + '\n');
  const lines = [reference ? '# Approved current UI references' : '# Current UI quality', '',
    `**${report.passed}/${report.states} PASS**`, '',
    'Checks: visible surfaces, one stage column, viewport/hit targets, type sizes, backed reading text,',
    'computed text contrast, physical panel paint, rounded clipping, save outcome and anchor stability.',
    reference ? 'Versioned approved geometry/type/paint reference; validation never creates a baseline.' :
      'No historical coordinates, feature count, pixel threshold or self-baseline is used.', '',
    '| Case | Result | Issues |', '| --- | --- | --- |'];
  for (const row of rows) lines.push(`| ${row.name} | ${row.pass ? 'PASS' : 'FAIL'} | ` +
    row.issues.map((issue) => `${issue.rule}: ${issue.target} (${issue.detail})`.replaceAll('|', '\\|')).join('<br>') + ' |');
  await writeFile(path.join(out, 'report.md'), lines.join('\n') + '\n');
  return !report.pass;
}
