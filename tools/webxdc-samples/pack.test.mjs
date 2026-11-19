// MIT License. Copyright (c) 2026 Yappers contributors.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { inflateRawSync } from "node:zlib";
import test from "node:test";

import { buildXdc, collectFiles } from "./pack.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const samples = join(here, "..", "..", "apps", "webxdc-samples");
const apps = ["checklist", "tictactoe"];

function readZip(buffer) {
  let end = -1;
  for (let index = buffer.length - 22; index >= 0; index -= 1) {
    if (buffer.readUInt32LE(index) === 0x06054b50) {
      end = index;
      break;
    }
  }
  if (end < 0) throw new Error("no end-of-central-directory record");
  const count = buffer.readUInt16LE(end + 10);
  let offset = buffer.readUInt32LE(end + 16);
  const entries = new Map();
  for (let index = 0; index < count; index += 1) {
    assert.equal(buffer.readUInt32LE(offset), 0x02014b50);
    const method = buffer.readUInt16LE(offset + 10);
    const compressed = buffer.readUInt32LE(offset + 20);
    const uncompressed = buffer.readUInt32LE(offset + 24);
    const nameLength = buffer.readUInt16LE(offset + 28);
    const extraLength = buffer.readUInt16LE(offset + 30);
    const commentLength = buffer.readUInt16LE(offset + 32);
    const localOffset = buffer.readUInt32LE(offset + 42);
    const name = buffer.subarray(offset + 46, offset + 46 + nameLength).toString("utf8");
    const localName = buffer.readUInt16LE(localOffset + 26);
    const localExtra = buffer.readUInt16LE(localOffset + 28);
    const start = localOffset + 30 + localName + localExtra;
    const body = buffer.subarray(start, start + compressed);
    entries.set(name, {
      method,
      bytes: method === 8 ? inflateRawSync(body) : body,
      uncompressed,
    });
    offset += 46 + nameLength + extraLength + commentLength;
  }
  return entries;
}

for (const app of apps) {
  test(`${app} packs every source file into a deterministic .xdc`, () => {
    const directory = join(samples, app);
    const files = collectFiles(directory);
    const names = files.map((file) => file.name);
    for (const required of ["index.html", "manifest.toml", "icon.png", "app.js", "logic.js", "style.css", "LICENSE"]) {
      assert.ok(names.includes(required), `${app} must pack ${required}`);
    }
    assert.equal(names.some((name) => name.endsWith(".test.mjs")), false);

    const first = buildXdc(directory);
    const second = buildXdc(directory);
    assert.ok(first.equals(second), "two builds must be byte-identical");
    assert.deepEqual(first.subarray(0, 4), Buffer.from([0x50, 0x4b, 0x03, 0x04]));
    assert.deepEqual(
      first.subarray(0, 8),
      Buffer.from([0x50, 0x4b, 0x03, 0x04, 20, 0, 0x00, 0x08]),
    );

    const entries = readZip(first);
    assert.equal(entries.size, files.length);
    for (const file of files) {
      const entry = entries.get(file.name);
      assert.ok(entry, `${file.name} is in the archive`);
      assert.equal(entry.uncompressed, file.data.length);
      assert.deepEqual(entry.bytes, file.data, `${file.name} round-trips`);
    }
    assert.deepEqual(entries.get("icon.png").bytes.subarray(0, 8), Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]));
  });
}

test("pack refuses an app without its required files", () => {
  const directory = mkdtempSync(join(tmpdir(), "yappers-xdc-missing-"));
  writeFileSync(join(directory, "manifest.toml"), "name = \"Incomplete\"\n");
  assert.throws(() => buildXdc(directory), /index\.html is missing/);
});

test("the pack command writes an .xdc", () => {
  const output = join(mkdtempSync(join(tmpdir(), "yappers-xdc-cli-")), "checklist.xdc");
  const result = spawnSync(
    process.execPath,
    [join(here, "pack.mjs"), join(samples, "checklist"), "--out", output],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 0, result.stderr);
  assert.equal(existsSync(output), true);
  assert.match(result.stdout.trim(), /checklist\.xdc$/);
});
