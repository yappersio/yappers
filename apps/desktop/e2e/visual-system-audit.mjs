import assert from "node:assert/strict";
import { readdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";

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
  for (const file of cssFiles) {
    const css = await readFile(file, "utf8");
    for (const match of css.matchAll(/(--hub-[a-z0-9-]+)\s*:/gi)) {
      tokenDefinitions.add(match[1]);
    }
  }
  // Runtime geometry and per-instance values are written from components (inline style keys
  // and setProperty); a quoted `--hub-*` name in TS/TSX is such a definition.
  for (const file of files.filter((name) => /\.tsx?$/.test(name))) {
    const source = await readFile(file, "utf8");
    for (const match of source.matchAll(/["'`](--hub-[a-z0-9-]+)["'`]/gi)) {
      tokenDefinitions.add(match[1]);
    }
  }

  const rawStyleViolations = [];
  const undefinedTokenUses = [];
  for (const file of cssFiles) {
    const relative = relativePath(sourceRoot, file);
    const css = await readFile(file, "utf8");
    if (
      relative !== "styles/tokens/foundation.css" &&
      relative !== "styles/tokens/semantic.css"
    ) {
      collectMatches(
        rawStyleViolations,
        relative,
        css,
        /#[0-9a-f]{3,8}\b|\b(?:rgb|hsl)a?\(/gi,
        "raw-color",
      );
      collectMatches(
        rawStyleViolations,
        relative,
        css,
        /border-radius:\s*\d+(?:\.\d+)?px/gi,
        "raw-radius",
      );
    }
    if (relative !== "styles/tokens/motion.css") {
      collectMatches(
        rawStyleViolations,
        relative,
        css,
        /\b\d+(?:\.\d+)?ms\b/g,
        "raw-motion-time",
      );
    }
    if (relative !== "styles/materials/surfaces.css") {
      collectDeclarations(
        rawStyleViolations,
        relative,
        css,
        /backdrop-filter:\s*([^;]+);/gi,
        "local-glass-recipe",
        (value) => value !== "none" && !value.startsWith("var("),
      );
    }
    collectDeclarations(
      rawStyleViolations,
      relative,
      css,
      /box-shadow:\s*([^;]+);/gi,
      "raw-shadow",
      (value) => value !== "none" && !value.startsWith("var("),
    );
    collectMatches(
      rawStyleViolations,
      relative,
      css,
      /z-index:\s*-?\d+\b/gi,
      "raw-z-index",
    );
    for (const match of css.matchAll(/var\((--hub-[a-z0-9-]+)/gi)) {
      if (tokenDefinitions.has(match[1])) continue;
      const line = css.slice(0, match.index).split(/\r?\n/).length;
      undefinedTokenUses.push({
        file: relative,
        line,
        token: match[1],
      });
    }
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

function collectMatches(target, file, source, pattern, kind) {
  for (const match of source.matchAll(pattern)) {
    const line = source.slice(0, match.index).split(/\r?\n/).length;
    target.push({ kind, file, line, value: match[0] });
  }
}

function collectDeclarations(target, file, source, pattern, kind, rejected) {
  for (const match of source.matchAll(pattern)) {
    const value = match[1].trim();
    if (!rejected(value)) continue;
    const line = source.slice(0, match.index).split(/\r?\n/).length;
    target.push({ kind, file, line, value: match[0] });
  }
}
