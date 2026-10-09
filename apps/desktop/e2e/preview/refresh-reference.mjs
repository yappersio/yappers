// Explicit developer capture command. Validation never imports or invokes this command.
import { mkdir, writeFile } from 'node:fs/promises';
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { previewIds } from './index.mjs';
import { normalizeReferenceFrame, probeReference } from './reference-page.mjs';
import { compareReference } from './reference-rules.mjs';

if (!process.argv.includes('--refresh')) throw new Error('Explicit --refresh is required');
const here = path.dirname(fileURLToPath(import.meta.url));
const directory = path.resolve(here, '../../../../docs/design/references/ui-2026-10-07');
const portIndex = process.argv.indexOf('--port');
const port = portIndex < 0 ? 5174 : Number(process.argv[portIndex + 1]);
const looks = ['sky-light', 'sky-dark', 'night-dark', 'lens-light', 'lens-dark',
  'horizon-dark', 'pixel-light', 'pixel-dark', 'relay-dark'];
const browser = await chromium.launch({ channel: 'msedge', headless: true });
await mkdir(directory, { recursive: true });
await writeFile(path.join(directory, 'manifest.json'), JSON.stringify({ version: 1,
  review: { status: 'capture-in-progress' }, files: [] }, null, 2) + '\n');
const files = [], repeat = [], jobs = looks.flatMap((look) => ['chat', 'voice'].map((state) => ({ look, state })));
async function capture(look, state) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 },
    deviceScaleFactor: 1, locale: 'en-US', colorScheme: look.endsWith('light') ? 'light' : 'dark' });
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  try {
    const route = `/spaces/${previewIds.space('tokyo')}/channels/${previewIds.channel('tokyo',
      state === 'voice' ? 'lounge' : 'general')}`;
    const query = new URLSearchParams({ scenario: state === 'voice' ? 'voice-connected' : 'default',
      look, locale: 'en', quality: 'full', route, run: 'none' });
    await page.goto(`http://127.0.0.1:${port}/?${query}`);
    await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
    await page.evaluate(() => window.__HUB_PREVIEW__.ready);
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(2500);
    // Freeze CSS/WAAPI motion only. Backend timers and fixture controllers stay live.
    await page.evaluate(normalizeReferenceFrame);
    await page.waitForTimeout(100);
    if (errors.length) throw new Error(errors.join('; '));
    return { snapshot: await page.evaluate(probeReference, { state, look }), page, context };
  } catch (error) { await context.close(); throw error; }
}
async function worker() {
  while (jobs.length) {
    const { look, state } = jobs.shift(), name = `${look}--${state}`;
    const first = await capture(look, state);
    try {
      if (first.snapshot.missing.length) throw new Error(`${name}: ${first.snapshot.missing.join(', ')}`);
      await first.page.screenshot({ path: path.join(directory, `${name}.png`) });
      await writeFile(path.join(directory, `${name}.json`), JSON.stringify(first.snapshot, null, 2) + '\n');
      files.push(`${name}.json`, `${name}.png`);
    } finally { await first.context.close(); }
    const second = await capture(look, state);
    try {
      const issues = compareReference(second.snapshot, first.snapshot);
      repeat.push({ name, pass: issues.length === 0, issues });
      console.log(`${issues.length ? 'FAIL' : 'PASS'} ${name}: ${issues.length}`, issues);
    } finally { await second.context.close(); }
  }
}
try { await Promise.all([worker(), worker()]); } finally { await browser.close(); }
const manifest = { version: 1, date: '2026-10-07', renderSource: execFileSync('git', ['rev-parse', 'HEAD'],
  { cwd: here, encoding: 'utf8' }).trim(), uiSource: 'e9b202ad',
  qualityEvidence: 'apps/desktop/e2e/preview/out/professional-gate-2026-10-07/verified/report.json',
  qualityResult: '216/216 PASS (parent-verified)',
  purpose: 'Owner requested current-feature reference refresh on 2026-10-07; historical concepts preserved.',
  review: { status: 'pending-agent-review', reviewer: 'audit_visual',
    authorization: 'Owner requested reference refresh; agent review does not imply owner reviewed these PNGs.' },
  canonical: { locale: 'en', viewport: { width: 1440, height: 900 }, scale: 1, looks,
    states: ['chat', 'voice'], scenarios: { chat: 'default', voice: 'voice-connected' }, settleMs: 2500 },
  excludes: ['clock values', 'participant names/text', 'speaking indicators/shadows', 'world image pixels',
    'timestamps', 'message text', 'async backend timers', 'voice tile total height (speaking status changes)'],
  comparison: '1px geometry tolerance; exact computed font, color, border and radius; missing reference fails',
  files: files.sort(), repeat: repeat.sort((a, b) => a.name.localeCompare(b.name)) };
await writeFile(path.join(directory, 'manifest.json'), JSON.stringify(manifest, null, 2) + '\n');
if (repeat.some((row) => !row.pass)) process.exitCode = 1;
