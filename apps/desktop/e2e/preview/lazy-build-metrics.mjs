// Read Vite's real manifest, including the entry's complete static dependency graph.
import { readFile, readdir, mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';

const here = path.dirname(fileURLToPath(import.meta.url));
const desktop = path.resolve(here, '../..');
const build = path.resolve(desktop, process.argv[2] ?? '.ui-local/lazy-before-final');
const label = process.argv[3] ?? 'before-build';
const manifest = JSON.parse(await readFile(path.join(build, '.vite/manifest.json'), 'utf8'));
const files = new Set(), visited = new Set();
function visit(key) {
  if (visited.has(key)) return;
  visited.add(key);
  const chunk = manifest[key];
  if (!chunk) throw new Error(`Missing static chunk ${key}`);
  if (chunk.file.endsWith('.js')) files.add(chunk.file);
  for (const css of chunk.css ?? []) files.add(css);
  for (const dependency of chunk.imports ?? []) visit(dependency);
}
visit('index.html');
async function measure(file) {
  const bytes = await readFile(path.join(build, file));
  return { file, rawBytes: bytes.length, gzipBytes: gzipSync(bytes).length };
}
const initial = await Promise.all([...files].sort().map(measure));
const cssAssets = await Promise.all((await readdir(path.join(build, 'assets')))
  .filter((file) => file.endsWith('.css')).sort().map((file) => measure(`assets/${file}`)));
const sum = (extension) => initial.filter((file) => file.file.endsWith(extension))
  .reduce((total, file) => ({ rawBytes: total.rawBytes + file.rawBytes,
    gzipBytes: total.gzipBytes + file.gzipBytes }), { rawBytes: 0, gzipBytes: 0 });
const entry = await measure(manifest['index.html'].file);
const report = { label, build, entry, staticJS: sum('.js'), staticCSS: sum('.css'), initial, cssAssets,
  note: 'Static entry graph excludes dynamic resources. Report startup CSS/JS separately from browser measurements.' };
const out = path.join(here, 'out/lazy-2026-10-07');
await mkdir(out, { recursive: true });
await writeFile(path.join(out, `${label}.json`), JSON.stringify(report, null, 2) + '\n');
console.log(JSON.stringify({ label, entry, staticJS: report.staticJS, staticCSS: report.staticCSS,
  cssAssets: cssAssets.length }, null, 2));
