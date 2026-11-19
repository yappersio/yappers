// Regenerate every app icon from the SVG sources in src-tauri/icons with the pinned Tauri CLI.
// app-icon.json gives the desktop set and Android's adaptive, legacy, round and themed launcher
// icons. iOS rounds its icons itself, so its AppIcon set comes from the full-bleed
// app-icon-ios.svg, saved without the alpha channel the App Store refuses; macOS does not, so
// icon.icns comes from app-icon-macos.svg, the icon on Apple's grid (824 of 1024, with a
// transparent margin).
//
// The per-look set (lane app-icon, 2026-11-19) is composed by app-icon-looks.mjs from each
// look's brand mark and its colour tokens, then rasterized by the same CLI: every look gets a
// runtime PNG, a multi-size Windows .ico, a macOS .icns, Android launcher assets and (for the
// nine non-default looks) an iOS alternate icon set. The default look, sky-light, reads the
// approved root sources and copies the shipped root assets, so today's icon stays
// byte-identical. Run from apps/desktop:
//   node scripts/generate-app-icons.mjs             (root set + look set)
//   node scripts/generate-app-icons.mjs --looks-only
//   node scripts/generate-app-icons.mjs --contact e2e/preview/out/app-icon/contact-sheet.png
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  copyFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { crc32, deflateSync, inflateSync } from 'node:zlib';

import {
  DEFAULT_LOOK, LOOK_IDS, SOURCE_FILES, buildLookIconSources, sourceHash,
} from './app-icon-looks.mjs';

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const icons = path.join(desktop, 'src-tauri/icons');
const looks = path.join(icons, 'looks');
const appIconSet = path.join(desktop, 'src-tauri/gen/apple/Assets.xcassets/AppIcon.appiconset');
const assets = path.join(desktop, 'src-tauri/gen/apple/Assets.xcassets');
const androidRes = path.join(desktop, 'src-tauri/gen/android/app/src/main/res');
const cli = path.join(desktop, 'node_modules/@tauri-apps/cli/tauri.js');

const ANDROID_DENSITIES = ['mdpi', 'hdpi', 'xhdpi', 'xxhdpi', 'xxxhdpi'];
const IOS_ALIASES = {
  'sky-dark': 'AppIconSkyDark',
  'night-dark': 'AppIconNightDark',
  'lens-light': 'AppIconLensLight',
  'lens-dark': 'AppIconLensDark',
  'horizon-dark': 'AppIconHorizonDark',
  'pixel-light': 'AppIconPixelLight',
  'pixel-dark': 'AppIconPixelDark',
  'relay-dark': 'AppIconRelayDark',
  'terminal-dark': 'AppIconTerminalDark',
};

function tauriIcon(source, output) {
  const args = [cli, 'icon', source, ...(output ? ['--output', output] : [])];
  execFileSync(process.execPath, args, { cwd: desktop, stdio: 'inherit' });
}

function chunk(type, data) {
  const head = Buffer.alloc(8);
  head.writeUInt32BE(data.length, 0);
  head.write(type, 4, 'latin1');
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])), 0);
  return Buffer.concat([head, data, crc]);
}

/**
 * The ICNS writer emits its chunks in hash-map order, so two runs differ.
 * Sorting the same chunks makes the checked-in file deterministic; macOS
 * reads them in any order.
 */
function normaliseIcns(icns) {
  const chunks = [];
  let offset = 8;
  while (offset < icns.length) {
    const type = icns.toString('latin1', offset, offset + 4);
    const length = icns.readUInt32BE(offset + 4);
    if (length < 8 || offset + length > icns.length) throw Error('bad ICNS chunk');
    chunks.push({ type, bytes: icns.subarray(offset, offset + length) });
    offset += length;
  }
  chunks.sort((a, b) => a.type.localeCompare(b.type));
  const total = 8 + chunks.reduce((sum, chunk) => sum + chunk.bytes.length, 0);
  const header = Buffer.alloc(8);
  header.write('icns', 0, 'latin1');
  header.writeUInt32BE(total, 4);
  return Buffer.concat([header, ...chunks.map((chunk) => chunk.bytes)]);
}

// The CLI writes 8-bit RGBA; an opaque one becomes RGB, anything else is refused.
function opaqueRgb(png) {
  const image = decodeRgba(png);
  let offset = 8;
  let header;
  while (offset < png.length) {
    const length = png.readUInt32BE(offset);
    const type = png.toString('latin1', offset + 4, offset + 8);
    if (type === 'IHDR') header = Buffer.from(png.subarray(offset + 8, offset + 8 + length));
    offset += length + 12;
  }
  const rgb = Buffer.alloc(image.height * (image.width * 3 + 1));
  for (let y = 0; y < image.height; y++) {
    for (let x = 0; x < image.width; x++) {
      const source = (y * image.width + x) * 4;
      // The rasterizer rounds the full-bleed edge to 254; anything with a real
      // transparent area is still refused.
      if (image.data[source + 3] < 250) throw Error('icon is not opaque');
      image.data.copy(rgb, y * (image.width * 3 + 1) + 1 + x * 3, source, source + 3);
    }
  }
  header[9] = 2;
  return Buffer.concat([png.subarray(0, 8), chunk('IHDR', header),
    chunk('IDAT', deflateSync(rgb, { level: 9 })), chunk('IEND', Buffer.alloc(0))]);
}

// 8-bit RGBA PNG to raw pixels; the same filter reader the opaque writer uses.
function decodeRgba(png) {
  let offset = 8;
  let header;
  const compressed = [];
  while (offset < png.length) {
    const length = png.readUInt32BE(offset);
    const type = png.toString('latin1', offset + 4, offset + 8);
    const data = png.subarray(offset + 8, offset + 8 + length);
    if (type === 'IHDR') header = data;
    if (type === 'IDAT') compressed.push(data);
    offset += length + 12;
  }
  const width = header.readUInt32BE(0);
  const height = header.readUInt32BE(4);
  if (header[8] !== 8 || header[9] !== 6 || header[12] !== 0) throw Error('not 8-bit RGBA');
  const raw = inflateSync(Buffer.concat(compressed));
  const stride = width * 4;
  const rgba = Buffer.alloc(height * stride);
  let previous = Buffer.alloc(stride);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    const row = Buffer.from(raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1)));
    for (let x = 0; x < stride; x++) {
      const left = x >= 4 ? row[x - 4] : 0;
      const up = previous[x];
      const corner = x >= 4 ? previous[x - 4] : 0;
      const guess = left + up - corner;
      const [pa, pb, pc] = [Math.abs(guess - left), Math.abs(guess - up), Math.abs(guess - corner)];
      const paeth = pa <= pb && pa <= pc ? left : pb <= pc ? up : corner;
      const predictor = [0, left, up, (left + up) >> 1, paeth][filter];
      row[x] = (row[x] + predictor) & 0xff;
    }
    row.copy(rgba, y * stride);
    previous = row;
  }
  return { width, height, data: rgba };
}

function encodeRgb(width, height, rgb) {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 2;
  const raw = Buffer.alloc(height * (width * 3 + 1));
  for (let y = 0; y < height; y++) rgb.copy(raw, y * (width * 3 + 1) + 1, y * width * 3, (y + 1) * width * 3);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk('IHDR', header), chunk('IDAT', deflateSync(raw, { level: 9 })), chunk('IEND', Buffer.alloc(0))]);
}

function lookCss(look) {
  return readFileSync(path.join(desktop, `src/styles/tokens/looks/${look}.css`), 'utf8');
}

function writeSources() {
  const hashes = {};
  const defaultFiles = Object.fromEntries(SOURCE_FILES.map((name) => [name, readFileSync(path.join(icons, name), 'utf8')]));
  hashes[DEFAULT_LOOK] = sourceHash(defaultFiles);
  for (const look of LOOK_IDS) {
    if (look === DEFAULT_LOOK) continue;
    const files = buildLookIconSources(look, lookCss(look));
    if (files === null) continue;
    const directory = path.join(looks, look);
    mkdirSync(directory, { recursive: true });
    for (const name of SOURCE_FILES) writeFileSync(path.join(directory, name), files[name]);
    writeFileSync(path.join(directory, 'app-icon.json'), JSON.stringify({
      default: 'app-icon.svg',
      bg_color: readBackground(look),
      android_fg: 'app-icon-android-foreground.svg',
      android_fg_scale: 100,
      android_monochrome: 'app-icon-android-monochrome.svg',
    }, null, 2) + '\n');
    hashes[look] = sourceHash(files);
  }
  return hashes;
}

function fileHash(path_) {
  return createHash('sha256').update(readFileSync(path_)).digest('hex');
}

function writeManifest(sourceHashes) {
  const runtime = Object.fromEntries(LOOK_IDS.map((look) => {
    const directory = path.join(looks, look);
    return [look, Object.fromEntries(['icon.png', 'icon-256.png', 'icon.ico', 'icon.icns'].map((name) =>
      [name, fileHash(path.join(directory, name))]))];
  }));
  mkdirSync(looks, { recursive: true });
  writeFileSync(path.join(looks, 'manifest.json'), JSON.stringify({
    default: DEFAULT_LOOK,
    source_files: SOURCE_FILES,
    looks: sourceHashes,
    runtime,
  }, null, 2) + '\n');
}

function readBackground(look) {
  const css = lookCss(look);
  const tokens = {};
  for (const match of css.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)) tokens[match[1]] = match[2].trim();
  const resolved = (tokens['--hub-bg-window'] ?? '').replace(/var\((--[\w-]+)\)/g, (_, name) => tokens[name] ?? '');
  return /^#[0-9a-f]{6}$/i.test(resolved) ? resolved : '#101114';
}

function copyDefaultRuntime() {
  const directory = path.join(looks, DEFAULT_LOOK);
  mkdirSync(directory, { recursive: true });
  for (const name of ['icon.png', 'icon-256.png', 'icon.ico', 'icon.icns']) {
    const source = path.join(icons, name === 'icon-256.png' ? '128x128@2x.png' : name);
    copyFileSync(source, path.join(directory, name));
  }
}

function copyAndroid(look, scratch) {
  const suffix = look.replace('-', '_');
  for (const density of ANDROID_DENSITIES) {
    const from = path.join(scratch, 'android', `mipmap-${density}`);
    const to = path.join(androidRes, `mipmap-${density}`);
    mkdirSync(to, { recursive: true });
    for (const [source, target] of [
      ['ic_launcher.png', `ic_launcher_${suffix}.png`],
      ['ic_launcher_round.png', `ic_launcher_${suffix}_round.png`],
      ['ic_launcher_foreground.png', `ic_launcher_${suffix}_foreground.png`],
      ['ic_launcher_monochrome.png', `ic_launcher_${suffix}_monochrome.png`],
    ]) copyFileSync(path.join(from, source), path.join(to, target));
  }
  const adaptive = readFileSync(path.join(scratch, 'android/mipmap-anydpi-v26/ic_launcher.xml'), 'utf8')
    .replaceAll('@mipmap/ic_launcher_foreground', `@mipmap/ic_launcher_${suffix}_foreground`)
    .replaceAll('@mipmap/ic_launcher_monochrome', `@mipmap/ic_launcher_${suffix}_monochrome`)
    .replaceAll('@color/ic_launcher_background', `@color/ic_launcher_${suffix}_background`);
  writeFileSync(path.join(androidRes, 'mipmap-anydpi-v26', `ic_launcher_${suffix}.xml`), adaptive);
}

function writeAndroidColours() {
  const rows = LOOK_IDS.filter((look) => look !== DEFAULT_LOOK).map((look) =>
    `  <color name="ic_launcher_${look.replace('-', '_')}_background">${readBackground(look)}</color>`);
  writeFileSync(path.join(androidRes, 'values', 'ic_launcher_looks.xml'),
    `<?xml version="1.0" encoding="utf-8"?>\n<resources>\n${rows.join('\n')}\n</resources>\n`);
}

function copyIos(look, scratch) {
  const alias = IOS_ALIASES[look];
  if (alias === undefined) return;
  const target = path.join(assets, `${alias}.appiconset`);
  mkdirSync(target, { recursive: true });
  const contents = readFileSync(path.join(appIconSet, 'Contents.json'), 'utf8');
  writeFileSync(path.join(target, 'Contents.json'), contents);
  for (const name of readdirSync(path.join(scratch, 'ios'))) {
    const png = readFileSync(path.join(scratch, 'ios', name));
    writeFileSync(path.join(target, name), opaqueRgb(png));
  }
}

function writeLookAssets() {
  copyDefaultRuntime();
  for (const look of LOOK_IDS) {
    if (look === DEFAULT_LOOK) continue;
    const directory = path.join(looks, look);
    const scratch = mkdtempSync(path.join(tmpdir(), 'yappers-look-icon-'));
    try {
      tauriIcon(path.join(directory, 'app-icon.json'), scratch);
      copyFileSync(path.join(scratch, 'icon.png'), path.join(directory, 'icon.png'));
      copyFileSync(path.join(scratch, '128x128@2x.png'), path.join(directory, 'icon-256.png'));
      copyFileSync(path.join(scratch, 'icon.ico'), path.join(directory, 'icon.ico'));
      writeFileSync(path.join(directory, 'icon.icns'), normaliseIcns(readFileSync(path.join(scratch, 'icon.icns'))));
      copyAndroid(look, scratch);
      copyIos(look, scratch);
    } finally {
      removeScratch(scratch);
    }
  }
  writeAndroidColours();
}

function removeScratch(directory) {
  // The temporary directory this script made for the CLI's output.
  rmSync(directory, { recursive: true, force: true });
}

/** Writes the 10 icons at 256 px into a 5 x 2 contact sheet. */
function contactSheet(target) {
  const columns = 5;
  const size = 256;
  const rows = Math.ceil(LOOK_IDS.length / columns);
  const width = columns * size;
  const height = rows * size;
  const background = Buffer.from([16, 17, 20]);
  const rgb = Buffer.alloc(width * height * 3);
  for (let pixel = 0; pixel < width * height; pixel++) background.copy(rgb, pixel * 3);
  LOOK_IDS.forEach((look, index) => {
    const image = decodeRgba(readFileSync(path.join(looks, look, 'icon-256.png')));
    if (image.width !== size || image.height !== size) throw Error(`${look} is not ${size}px`);
    const left = (index % columns) * size;
    const top = Math.floor(index / columns) * size;
    for (let y = 0; y < size; y++) {
      for (let x = 0; x < size; x++) {
        const source = (y * size + x) * 4;
        if (image.data[source + 3] === 0) continue;
        const destination = ((top + y) * width + left + x) * 3;
        image.data.copy(rgb, destination, source, source + 3);
      }
    }
  });
  mkdirSync(path.dirname(target), { recursive: true });
  writeFileSync(target, encodeRgb(width, height, rgb));
}

export function generateLookIcons({ root = true, contact = null } = {}) {
  const hashes = writeSources();
  if (root) tauriIcon('app-icon.json');
  writeLookAssets();
  writeManifest(hashes);
  if (contact !== null) contactSheet(path.resolve(desktop, contact));
}

function main() {
  const arguments_ = process.argv.slice(2);
  const looksOnly = arguments_.includes('--looks-only');
  const contactIndex = arguments_.indexOf('--contact');
  const contact = contactIndex < 0 ? null : arguments_[contactIndex + 1];
  generateLookIcons({ root: !looksOnly, contact });
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) main();

export { contactSheet, decodeRgba, encodeRgb, opaqueRgb, writeSources };
