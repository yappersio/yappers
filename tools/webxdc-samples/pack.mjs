#!/usr/bin/env node
// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Build a deterministic .xdc zip from a sample app directory. No dependency and
// no build step: the app directory is the app.
//
//   node tools/webxdc-samples/pack.mjs apps/webxdc-samples/checklist
//
// Default output: apps/webxdc-samples/dist/<directory-name>.xdc

import { deflateRawSync } from "node:zlib";
import { existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const SKIP_DIRECTORIES = new Set(["node_modules", ".git", "dist"]);
const SKIP_FILES = new Set([".DS_Store", "Thumbs.db"]);

function crc32(bytes) {
  let crc = 0xffffffff;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function chooseMethod(data) {
  const deflated = deflateRawSync(data, { level: 9 });
  return deflated.length < data.length
    ? { method: 8, body: deflated }
    : { method: 0, body: data };
}

/** Every regular file in `directory`, relative with `/` separators, sorted. */
export function collectFiles(directory) {
  const root = resolve(directory);
  const files = [];

  function visit(current) {
    for (const name of readdirSync(current).sort()) {
      const path = join(current, name);
      const stat = lstatSync(path);
      if (stat.isSymbolicLink()) {
        throw new Error(`refusing a symlink: ${path}`);
      }
      if (stat.isDirectory()) {
        if (!SKIP_DIRECTORIES.has(name)) visit(path);
        continue;
      }
      if (!stat.isFile() || SKIP_FILES.has(name) || name.endsWith(".test.mjs")) {
        continue;
      }
      files.push({
        name: relative(root, path).split(sep).join("/"),
        data: readFileSync(path),
      });
    }
  }

  visit(root);
  if (files.length === 0) throw new Error(`no files in ${root}`);
  return files;
}

/** Build one deterministic ZIP archive from `entries`. */
export function buildZip(entries) {
  const local = [];
  const central = [];
  let offset = 0;
  for (const entry of entries) {
    const name = Buffer.from(entry.name, "utf8");
    const { method, body } = chooseMethod(entry.data);
    const crc = crc32(entry.data);

    const header = Buffer.alloc(30);
    header.writeUInt32LE(0x04034b50, 0);
    header.writeUInt16LE(20, 4);
    header.writeUInt16LE(0x0800, 6);
    header.writeUInt16LE(method, 8);
    header.writeUInt16LE(0, 10);
    header.writeUInt16LE(33, 12);
    header.writeUInt32LE(crc, 14);
    header.writeUInt32LE(body.length, 18);
    header.writeUInt32LE(entry.data.length, 22);
    header.writeUInt16LE(name.length, 26);
    header.writeUInt16LE(0, 28);
    local.push(header, name, body);

    const directory = Buffer.alloc(46);
    directory.writeUInt32LE(0x02014b50, 0);
    directory.writeUInt16LE(20, 4);
    directory.writeUInt16LE(20, 6);
    directory.writeUInt16LE(0x0800, 8);
    directory.writeUInt16LE(method, 10);
    directory.writeUInt16LE(0, 12);
    directory.writeUInt16LE(33, 14);
    directory.writeUInt32LE(crc, 16);
    directory.writeUInt32LE(body.length, 20);
    directory.writeUInt32LE(entry.data.length, 24);
    directory.writeUInt16LE(name.length, 28);
    directory.writeUInt16LE(0, 30);
    directory.writeUInt16LE(0, 32);
    directory.writeUInt16LE(0, 34);
    directory.writeUInt16LE(0, 36);
    directory.writeUInt32LE(0, 38);
    directory.writeUInt32LE(offset, 42);
    central.push(directory, name);

    offset += header.length + name.length + body.length;
  }

  const centralSize = central.reduce((total, buffer) => total + buffer.length, 0);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(0, 4);
  end.writeUInt16LE(0, 6);
  end.writeUInt16LE(entries.length, 8);
  end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(centralSize, 12);
  end.writeUInt32LE(offset, 16);
  end.writeUInt16LE(0, 20);

  return Buffer.concat([...local, ...central, end]);
}

/** Build one app directory into `.xdc` bytes. */
export function buildXdc(directory) {
  const files = collectFiles(directory);
  for (const required of ["index.html", "manifest.toml", "icon.png"]) {
    if (!files.some((file) => file.name === required)) {
      throw new Error(`${required} is missing from ${resolve(directory)}`);
    }
  }
  return buildZip(files);
}

function main(argv) {
  let directory = null;
  let out = null;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--out") {
      out = argv[index + 1] ?? null;
      index += 1;
    } else if (arg === "--help" || arg === "-h") {
      process.stderr.write("usage: node tools/webxdc-samples/pack.mjs <app-dir> [--out <app.xdc>]\n");
      return;
    } else if (!directory) {
      directory = arg;
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  if (!directory) {
    throw new Error("an app directory is required");
  }
  const source = resolve(directory);
  const target = resolve(
    out ?? join(dirname(fileURLToPath(import.meta.url)), "..", "..", "apps", "webxdc-samples", "dist", `${basename(source)}.xdc`),
  );
  if (!existsSync(source)) {
    throw new Error(`${source} does not exist`);
  }
  const bytes = buildXdc(source);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, bytes);
  process.stdout.write(`${target}\n`);
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(fileURLToPath(import.meta.url))) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`error: ${error.message}\n`);
    process.exit(1);
  }
}
