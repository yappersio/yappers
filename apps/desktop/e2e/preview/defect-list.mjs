// Merges the `layout-defects.jsonl` of several capture.mjs runs (`--overflow-report`,
// `--wrap-report`) into one deduplicated defect list grouped by component and part, with the
// counts by category on top: the work list of a layout pass, and its before/after numbers.
// `--notes <kind>` merges the runs' `layout-notes.jsonl` of that kind instead (`cut-covered`,
// `flex-wrap`, `small-target`).
//
//   node e2e/preview/defect-list.mjs <dir|file.jsonl>... [--notes kind] [--out file]
//
// A directory is a run's output directory (under e2e/preview/out/ when relative and not found
// as given). Prints the list, or writes it to `--out`.

import { access, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { countByCategory, formatDefectList, groupDefects } from "./wrap-rules.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));

async function exists(file) {
  return access(file).then(() => true, () => false);
}

async function resolveInput(input, name) {
  const file = input.endsWith(".jsonl") ? input : path.join(input, name);
  if (await exists(file)) return file;
  const underOut = path.join(here, "out", file);
  if (await exists(underOut)) return underOut;
  return null;
}

const argv = process.argv.slice(2);
const flags = new Map();
const inputs = [];
for (let index = 0; index < argv.length; index += 1) {
  if (argv[index] === "--out" || argv[index] === "--notes") flags.set(argv[index], argv[++index]);
  else inputs.push(argv[index]);
}
if (inputs.length === 0) throw new Error("usage: defect-list.mjs <dir|file.jsonl>... [--notes kind] [--out file]");
const notes = flags.get("--notes") ?? null;
const out = flags.get("--out") ?? null;

const entries = [];
for (const input of inputs) {
  const file = await resolveInput(input, notes === null ? "layout-defects.jsonl" : "layout-notes.jsonl");
  // A run without notes of any kind writes no notes file.
  if (file === null && notes !== null) continue;
  if (file === null) throw new Error(`no layout-defects.jsonl at ${input}`);
  for (const line of (await readFile(file, "utf8")).split("\n")) {
    if (line.trim() === "") continue;
    const entry = JSON.parse(line);
    if (notes === null || entry.kind === notes) entries.push(entry);
  }
}
const counts = countByCategory(entries);
const list = `${entries.length} entries\n${JSON.stringify(counts, null, 2)}\n\n${formatDefectList(groupDefects(entries))}`;
if (out === null) process.stdout.write(list);
else await writeFile(out, list);
