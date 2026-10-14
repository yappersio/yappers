// Regenerate every app icon from the SVG sources in src-tauri/icons with the pinned Tauri CLI.
// app-icon.json gives the desktop set and Android's adaptive, legacy, round and themed launcher
// icons. iOS rounds its icons itself, so its AppIcon set comes from the full-bleed
// app-icon-ios.svg, saved without the alpha channel the App Store refuses; macOS does not, so
// icon.icns comes from app-icon-macos.svg, the icon on Apple's grid (824 of 1024, with a
// transparent margin). Run from apps/desktop.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readdirSync, readFileSync, copyFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { crc32, deflateSync, inflateSync } from 'node:zlib';

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const icons = path.join(desktop, 'src-tauri/icons');
const appIconSet = path.join(desktop, 'src-tauri/gen/apple/Assets.xcassets/AppIcon.appiconset');
const cli = path.join(desktop, 'node_modules/@tauri-apps/cli/tauri.js');

function tauriIcon(source, output) {
  const args = [cli, 'icon', path.join(icons, source), ...(output ? ['--output', output] : [])];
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

// The CLI writes 8-bit RGBA; an opaque one becomes RGB, anything else is refused.
function opaqueRgb(png) {
  let offset = 8;
  let header;
  const compressed = [];
  while (offset < png.length) {
    const length = png.readUInt32BE(offset);
    const type = png.toString('latin1', offset + 4, offset + 8);
    const data = png.subarray(offset + 8, offset + 8 + length);
    if (type === 'IHDR') header = Buffer.from(data);
    if (type === 'IDAT') compressed.push(data);
    offset += length + 12;
  }
  const [width, height] = [header.readUInt32BE(0), header.readUInt32BE(4)];
  if (header[8] !== 8 || header[9] !== 6 || header[12] !== 0) throw Error('not 8-bit RGBA');
  const raw = inflateSync(Buffer.concat(compressed));
  const stride = width * 4;
  const rgb = Buffer.alloc(height * (width * 3 + 1));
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
    for (let x = 0; x < width; x++) {
      if (row[x * 4 + 3] !== 0xff) throw Error('icon is not opaque');
      row.copy(rgb, y * (width * 3 + 1) + 1 + x * 3, x * 4, x * 4 + 3);
    }
    previous = row;
  }
  header[9] = 2;
  return Buffer.concat([png.subarray(0, 8), chunk('IHDR', header),
    chunk('IDAT', deflateSync(rgb, { level: 9 })), chunk('IEND', Buffer.alloc(0))]);
}

tauriIcon('app-icon.json');
const scratch = mkdtempSync(path.join(tmpdir(), 'yappers-icons-'));
try {
  tauriIcon('app-icon-ios.svg', path.join(scratch, 'ios'));
  for (const name of readdirSync(path.join(scratch, 'ios/ios'))) {
    const png = readFileSync(path.join(scratch, 'ios/ios', name));
    writeFileSync(path.join(appIconSet, name), opaqueRgb(png));
  }
  tauriIcon('app-icon-macos.svg', path.join(scratch, 'macos'));
  copyFileSync(path.join(scratch, 'macos/icon.icns'), path.join(icons, 'icon.icns'));
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
