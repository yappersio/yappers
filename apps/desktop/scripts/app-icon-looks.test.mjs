// The look icon generator is deterministic and covers every look id. Run from
// apps/desktop: node --test scripts/app-icon-looks.test.mjs
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  DEFAULT_LOOK, LOOK_IDS, SOURCE_FILES, buildLookIconSources, sourceHash,
} from './app-icon-looks.mjs';

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const icons = path.join(desktop, 'src-tauri/icons');
const looks = path.join(icons, 'looks');

function css(look) {
  return readFileSync(path.join(desktop, `src/styles/tokens/looks/${look}.css`), 'utf8');
}

function rootSources() {
  return Object.fromEntries(SOURCE_FILES.map((name) => [name, readFileSync(path.join(icons, name), 'utf8')]));
}

test('the generated look list is every token file, and the default is sky-light', () => {
  const files = readdirSync(path.join(desktop, 'src/styles/tokens/looks'))
    .filter((name) => name.endsWith('.css'))
    .map((name) => name.slice(0, -4))
    .sort();
  assert.deepEqual([...LOOK_IDS].sort(), files);
  assert.equal(LOOK_IDS.length, 10);
  assert.equal(DEFAULT_LOOK, 'sky-light');
});

test('the same look and tokens build the same source hash twice', () => {
  for (const look of LOOK_IDS) {
    if (look === DEFAULT_LOOK) continue;
    const first = sourceHash(buildLookIconSources(look, css(look)));
    const second = sourceHash(buildLookIconSources(look, css(look)));
    assert.equal(first, second, look);
  }
});

test('the checked-in hashes match the sources, and every source is a complete SVG', () => {
  const manifest = JSON.parse(readFileSync(path.join(looks, 'manifest.json'), 'utf8'));
  assert.equal(manifest.default, DEFAULT_LOOK);
  assert.deepEqual(manifest.source_files, SOURCE_FILES);
  assert.equal(sourceHash(rootSources()), manifest.looks[DEFAULT_LOOK]);
  for (const look of LOOK_IDS) {
    if (look === DEFAULT_LOOK) continue;
    const files = buildLookIconSources(look, css(look));
    assert.equal(sourceHash(files), manifest.looks[look], look);
    for (const name of SOURCE_FILES) {
      const svg = files[name];
      assert.match(svg, /^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg" viewBox="0 0 (1024 1024|108 108)"/, `${look}/${name}`);
      assert.doesNotMatch(svg, /var\(/, `${look}/${name}`);
      assert.match(svg, /<\/svg>\n$/, `${look}/${name}`);
    }
  }
});

test('the default look keeps the shipped root icon byte-identical', () => {
  assert.equal(buildLookIconSources(DEFAULT_LOOK, ''), null);
  assert.deepEqual(readFileSync(path.join(looks, DEFAULT_LOOK, 'icon.png')), readFileSync(path.join(icons, 'icon.png')));
  assert.deepEqual(readFileSync(path.join(looks, DEFAULT_LOOK, 'icon-256.png')), readFileSync(path.join(icons, '128x128@2x.png')));
  assert.deepEqual(readFileSync(path.join(looks, DEFAULT_LOOK, 'icon.ico')), readFileSync(path.join(icons, 'icon.ico')));
  assert.deepEqual(readFileSync(path.join(looks, DEFAULT_LOOK, 'icon.icns')), readFileSync(path.join(icons, 'icon.icns')));
});

test('the checked-in runtime assets match the manifest hashes', () => {
  const manifest = JSON.parse(readFileSync(path.join(looks, 'manifest.json'), 'utf8'));
  for (const look of LOOK_IDS) {
    for (const name of ['icon.png', 'icon-256.png', 'icon.ico', 'icon.icns']) {
      const hash = createHash('sha256').update(readFileSync(path.join(looks, look, name))).digest('hex');
      assert.equal(hash, manifest.runtime[look][name], `${look}/${name}`);
    }
  }
});

test('every look ships a runtime PNG, a multi-size ICO and an ICNS', () => {
  for (const look of LOOK_IDS) {
    const directory = path.join(looks, look);
    for (const name of ['icon.png', 'icon-256.png', 'icon.ico', 'icon.icns']) {
      const bytes = readFileSync(path.join(directory, name));
      assert.ok(bytes.length > 100, `${look}/${name}`);
    }
    const ico = readFileSync(path.join(directory, 'icon.ico'));
    assert.equal(ico.readUInt16LE(0), 0, `${look} ico reserved`);
    assert.equal(ico.readUInt16LE(2), 1, `${look} ico type`);
    assert.ok(ico.readUInt16LE(4) >= 4, `${look} ico sizes`);
  }
});

test('every non-default look has Android adaptive assets and an iOS alternate set', () => {
  for (const look of LOOK_IDS) {
    const suffix = look.replace('-', '_');
    if (look !== DEFAULT_LOOK) {
      for (const density of ['mdpi', 'hdpi', 'xhdpi', 'xxhdpi', 'xxxhdpi']) {
        for (const name of ['', '_round', '_foreground', '_monochrome']) {
          assert.ok(readFileSync(path.join(desktop,
            `src-tauri/gen/android/app/src/main/res/mipmap-${density}/ic_launcher_${suffix}${name}.png`)).length > 10);
        }
      }
      assert.match(readFileSync(path.join(desktop,
        `src-tauri/gen/android/app/src/main/res/mipmap-anydpi-v26/ic_launcher_${suffix}.xml`), 'utf8'),
      new RegExp(`ic_launcher_${suffix}_foreground`));
    }
  }
  const assets = readdirSync(path.join(desktop, 'src-tauri/gen/apple/Assets.xcassets'));
  for (const alias of ['SkyDark', 'NightDark', 'LensLight', 'LensDark', 'HorizonDark',
    'PixelLight', 'PixelDark', 'RelayDark', 'TerminalDark']) {
    assert.ok(assets.includes(`AppIcon${alias}.appiconset`), alias);
  }
});
