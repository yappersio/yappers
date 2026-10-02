// Generates runtime qualification data from Unicode's pinned Emoji 17 keyboard/display test.
// The input is a downloaded primary-source file, never fetched at application runtime.
import assert from "node:assert/strict";
import { readFile, writeFile } from "node:fs/promises";
const input = process.argv[2];
const output = process.argv[3];
if (!input || !output) throw new Error("Pass emoji-test-17.txt and the output JSON path");
const text = await readFile(input, "utf8");
assert.match(text, /^# Version: 17\.0$/m);
const glyphs = {};
let fullyQualified = 0;
let components = 0;
for (const match of text.matchAll(/^\s*([0-9A-F ]+)\s*;\s*(fully-qualified|component)\s*#/gm)) {
  const points = match[1].trim().split(/\s+/u);
  const key = points.filter((point) => point !== "FE0F")
    .map((point) => parseInt(point, 16).toString(16).toUpperCase().padStart(4, "0")).join("-");
  assert.equal(glyphs[key], undefined, `Duplicate normalized qualification ${key}`);
  glyphs[key] = String.fromCodePoint(...points.map((point) => parseInt(point, 16)));
  if (match[2] === "component") components += 1;
  else fullyQualified += 1;
}
assert.equal(fullyQualified, 3944);
assert.equal(components, 9);
await writeFile(output, JSON.stringify({
  version: "17.0",
  source: "https://www.unicode.org/Public/17.0.0/emoji/emoji-test.txt",
  license: "Unicode-3.0",
  copyright: "Copyright 2025 Unicode, Inc.",
  fullyQualified,
  components,
  glyphs,
}, null, 2) + "\n", "utf8");
console.log(JSON.stringify({ fullyQualified, components, glyphs: Object.keys(glyphs).length }));
const preferredText = Object.values(glyphs).filter((glyph) => {
  const points = [...glyph];
  return points.length === 2 && points[1] === "\uFE0F";
}).map((glyph) => glyph.codePointAt(0).toString(16).toUpperCase().padStart(4, "0"));
const textOutput = process.argv[4];
if (textOutput) await writeFile(textOutput,
  "// Default text symbols from the pinned Unicode Emoji 17 fully-qualified sequences.\n" +
  "// A plain symbol remains text unless its writer requested emoji presentation with FE0F.\n" +
  "export const EMOJI_TEXT_PRESENTATION = new Set(" + JSON.stringify(preferredText) + ");\n", "utf8");
