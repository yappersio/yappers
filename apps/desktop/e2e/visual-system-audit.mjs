import assert from "node:assert/strict";
import { readdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { inspectStylesheet } from "./visual-style-inventory.mjs";

const semanticIconNames = ["CircleAlert", "LoaderCircle", "CircleCheck", "X"];
const requiredRealConsumers = [
  "HubButton",
  "HubField",
  "HubSkeleton",
  "HubStatus",
  "HubTooltip",
  "HubAvatar",
  "HubEmptyState",
  "HubRow",
  "HubCombobox",
];

export async function runVisualSystemAudit({ desktopDir, artifacts }) {
  const sourceRoot = path.join(desktopDir, "src");
  const files = await walk(sourceRoot);
  const cssFiles = files.filter((file) => file.endsWith(".css"));
  const tsxFiles = files.filter((file) => file.endsWith(".tsx"));
  const indexPath = path.join(sourceRoot, "styles", "index.css");
  const indexLines = importOnlyStylesheet(await readFile(indexPath, "utf8"));
  const tokenDefinitions = new Set();
  const inventory = new Map();
  for (const file of cssFiles) {
    const css = await readFile(file, "utf8");
    const parsed = inspectStylesheet(relativePath(sourceRoot, file), css);
    inventory.set(file, parsed);
    for (const name of parsed.definitions) tokenDefinitions.add(name);
  }
  // Runtime geometry and per-instance values are written from components (inline style keys
  // and setProperty); a quoted `--hub-*` name in TS/TSX is such a definition.
  for (const file of files.filter((name) => /\.tsx?$/.test(name) && !/\.(?:test|spec)\.tsx?$/.test(name))) {
    const source = await readFile(file, "utf8");
    for (const match of source.matchAll(/["'`](--hub-[a-z0-9-]+)["'`]/gi)) {
      tokenDefinitions.add(match[1]);
    }
  }

  const rawStyleViolations = [];
  const undefinedTokenUses = [];
  for (const file of cssFiles) {
    const parsed = inventory.get(file);
    rawStyleViolations.push(...parsed.violations);
    undefinedTokenUses.push(...parsed.uses.filter(use => !tokenDefinitions.has(use.token)));
  }
  const directSemanticIconImports = [];
  const realConsumers = Object.fromEntries(
    requiredRealConsumers.map((name) => [name, []]),
  );
  for (const file of tsxFiles) {
    const relative = relativePath(sourceRoot, file);
    const source = await readFile(file, "utf8");
    const lucideImport = source.match(
      /import\s*\{([^}]*)\}\s*from\s*"lucide-react";/m,
    );
    if (lucideImport !== null) {
      for (const icon of semanticIconNames) {
        if (new RegExp(`\\b${icon}\\b`).test(lucideImport[1])) {
          directSemanticIconImports.push({ file: relative, icon });
        }
      }
    }
    if (
      relative.startsWith("test/") ||
      relative.startsWith("shared/ui/primitive/")
    ) {
      continue;
    }
    for (const primitive of requiredRealConsumers) {
      if (new RegExp(`\\b${primitive}\\b`).test(source)) {
        realConsumers[primitive].push(relative);
      }
    }
  }
  const report = {
    schemaVersion: 1,
    indexImportCount: indexLines.length,
    cssFileCount: cssFiles.length,
    rawStyleViolations,
    undefinedTokenUses,
    directSemanticIconImports,
    realConsumers,
  };
  await writeFile(
    path.join(artifacts, "visual-system-audit.json"),
    `${JSON.stringify(report, null, 2)}\n`,
    "utf8",
  );
  // Save the complete census even when the first invariant fails. Keep
  // every strict assertion: evidence must not hide the later failures.
  assert.deepEqual(rawStyleViolations, [], "feature-local visual constants remain");
  assert.deepEqual(undefinedTokenUses, [], "undefined Yappers visual tokens remain");
  assert.deepEqual(directSemanticIconImports, [], "repeated semantic Lucide roles bypass HubIcons");
  for (const [primitive, consumers] of Object.entries(realConsumers)) {
    assert.ok(consumers.length > 0, `${primitive} has no integrated route consumer`);
  }
}

export function importOnlyStylesheet(source) {
  const lines = source.replace(/\/\*[\s\S]*?\*\//g, "")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  assert.deepEqual(
    lines.filter((line) => !/^@import\s+[^;]+;$/.test(line)),
    [],
    "styles/index.css must remain an import-only composition root",
  );
  return lines;
}

async function walk(root) {
  const result = [];
  for (const entry of await readdir(root, { withFileTypes: true })) {
    const file = path.join(root, entry.name);
    if (entry.isDirectory()) {
      result.push(...(await walk(file)));
    } else {
      result.push(file);
    }
  }
  return result;
}

function relativePath(root, file) {
  return path.relative(root, file).replaceAll("\\", "/");
}
