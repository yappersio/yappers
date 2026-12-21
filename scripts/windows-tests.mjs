// The tests a release runs on Windows: every test only Windows compiles, every test beside code
// only Windows compiles, and those scripts/windows-required-tests.txt names. Read from the
// source, so a new Windows test joins by itself.
//
// Usage: node scripts/windows-tests.mjs names|filters [--not] PACKAGE...
//   names    one test path per line, for scripts/check-required-tests.mjs
//   filters  the same tests as libtest filters: a module's path when all its tests are chosen
// It reads rustfmt's layout (an item ends at a `}` as deep as its first line), not all of Rust.
import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");

// true or false on the Windows runner, undefined when it depends on something else (a feature).
export function onWindows(cfg) {
  const text = cfg.replace(/\s+/g, "");
  const call = text.match(/^(not|all|any)\((.*)\)$/);
  if (!call) {
    if (["windows", "test", "debug_assertions", 'target_os="windows"', 'target_arch="x86_64"', 'target_env="msvc"', "desktop"].includes(text)) return true;
    if (/^(unix|mobile|target_(os|arch|env|family)=.*)$/.test(text)) return false;
    return undefined;
  }
  const parts = [];
  let depth = 0, part = "";
  for (const character of call[2]) {
    if (character === "," && depth === 0) { parts.push(part); part = ""; continue; }
    depth += character === "(" ? 1 : character === ")" ? -1 : 0;
    part += character;
  }
  if (part) parts.push(part);
  const values = parts.map(onWindows);
  if (call[1] === "not") return values[0] === undefined ? undefined : !values[0];
  const decisive = call[1] === "any";
  if (values.includes(decisive)) return decisive;
  return values.includes(undefined) ? undefined : !decisive;
}

// Whether an item under `cfg` is there on Windows and on neither Linux nor macOS.
export function onlyWindows(cfg) {
  if (onWindows(cfg) === false) return false;
  const elsewhere = cfg.replace(/\b(windows|target_os\s*=\s*"windows"|target_env\s*=\s*"msvc")(?!\w)/g, 'target_os = "none"')
    .replace(/\bunix\b|target_os\s*=\s*"(linux|macos)"/g, "test");
  return elsewhere !== cfg && onWindows(elsewhere) === false;
}

const indentOf = (line) => line.length - line.trimStart().length;

// The source with its comments, strings and characters blanked, line for line: a brace in a text
// is none of the code's.
const structure = (source) => source.replace(
  /\/\/[^\n]*|\/\*[\s\S]*?\*\/|\bb?r(#*)"[\s\S]*?"\1|b?"(?:\\[\s\S]|[^"\\])*"|b?'(?:\\(?:u\{[^}]*\}|x..|.)|[^\\'\n])'/g,
  (text) => text.replace(/[^\n]/g, " "),
);

// Every test under the module in `file`, in the order of the source.
function walk(file, modulePath, directory, context, found) {
  const source = readFileSync(file, "utf8").replaceAll("\r\n", "\n");
  const lines = source.split("\n"), code = structure(source).split("\n");
  const inner = lines.filter((line) => /^#!\[cfg\(/.test(line)).map((line) => line.match(/^#!\[cfg\((.*)\)\]/)[1]);
  const state = {
    exists: inner.reduce((all, cfg) => both(all, onWindows(cfg)), context.exists),
    windows: context.windows || inner.some(onlyWindows),
  };
  // Setup code in a file of tests is no code of the product.
  const beside = !context.tests && lines.some((line, index) => isWindowsCode(lines, code, index));
  // Open inline modules: { name, indent, exists, windows }.
  const open = [];
  let attributes = [];
  for (let index = 0; index < lines.length; index++) {
    const line = code[index], text = line.trim();
    while (open.length > 0 && text.startsWith("}") && indentOf(line) <= open.at(-1).indent) open.pop();
    if (text.startsWith("#[")) {
      let attribute = lines[index].trim();
      while (!balanced(attribute) && index + 1 < lines.length) attribute += lines[++index].trim();
      attributes.push(attribute);
      continue;
    }
    if (text === "") continue;
    const cfgs = attributes.map((attribute) => attribute.match(/^#\[cfg\((.*)\)\]/)?.[1]).filter(Boolean);
    const outer = open.at(-1) ?? state;
    const here = { exists: cfgs.reduce((all, cfg) => both(all, onWindows(cfg)), outer.exists), windows: outer.windows || cfgs.some(onlyWindows) };
    const module = text.match(/^(?:pub(?:\([^)]*\))? )?mod (\w+)\s*([;{])/);
    const test = text.match(/^(?:pub(?:\([^)]*\))? )?(?:async )?fn (\w+)/);
    const names = [...modulePath, ...open.map(({ name }) => name)];
    if (module?.[2] === "{" && !text.endsWith("}")) open.push({ name: module[1], indent: indentOf(line), ...here });
    else if (module?.[2] === ";") {
      const named = attributes.map((attribute) => attribute.match(/^#\[path = "(.*)"\]/)?.[1]).find(Boolean);
      const base = path.join(directory, ...open.map(({ name }) => name));
      const child = named
        ? path.join(open.length > 0 ? base : path.dirname(file), named)
        : [path.join(base, `${module[1]}.rs`), path.join(base, module[1], "mod.rs")].find(existsSync);
      if (child && existsSync(child)) {
        const childDirectory = named || path.basename(child) === "mod.rs" ? path.dirname(child) : path.join(base, module[1]);
        // A module of tests in a file of its own belongs to the code it tests.
        const tests = context.tests || cfgs.includes("test") || /tests?$/.test(module[1]);
        walk(child, [...names, module[1]], childDirectory, { ...here, tests, beside: tests && (beside || context.beside === true) }, found);
      }
    } else if (test && attributes.some((attribute) => /^#\[(tokio::)?test\b/.test(attribute)) && here.exists !== false) {
      found.push({
        name: [...names, test[1]].join("::"),
        chosen: here.windows || beside || context.beside === true,
        certain: here.exists === true && !attributes.some((attribute) => /^#\[(ignore|cfg_attr\()/.test(attribute)),
      });
    }
    attributes = [];
  }
}

const both = (left, right) => left === false || right === false ? false : left === undefined || right === undefined ? undefined : true;

function balanced(text) {
  const count = (character) => text.split(character).length;
  return count("[") === count("]") && count("(") === count(")");
}

// Code of the product, not of its tests, that only Windows compiles, or a branch on Windows.
function isWindowsCode(lines, code, index) {
  const line = lines[index];
  if (/\bcfg!\(/.test(code[index])) return onlyWindows(line.match(/\bcfg!\((.*?)\)(?!\))/)?.[1] ?? "");
  const cfg = code[index].trim() === "" ? undefined : line.match(/^\s*#\[cfg\((.*)\)\]\s*$/)?.[1];
  if (!cfg || /\btest\b/.test(cfg) || !onlyWindows(cfg)) return false;
  let next = index + 1;
  while (next < lines.length && /^\s*(#\[|\/\/|$)/.test(lines[next])) {
    if (/#\[(cfg\(test|(tokio::)?test\b)/.test(lines[next])) return false;
    next++;
  }
  if (/^\s*(pub(\([^)]*\))? )?mod \w*tests?\b/.test(lines[next] ?? "")) return false;
  // Not inside a module of tests.
  for (let above = index, indent = indentOf(line); above >= 0; above--) {
    if (code[above].trim() === "" || indentOf(code[above]) >= indent) continue;
    indent = indentOf(code[above]);
    if (/^\s*(pub(\([^)]*\))? )?mod \w*tests?\b/.test(lines[above])) return false;
  }
  return true;
}

function members() {
  const manifest = readFileSync(path.join(root, "Cargo.toml"), "utf8");
  return [...manifest.match(/^members = \[(.*?)\]/ms)[1].matchAll(/"(.*?)"/g)].map(([, folder]) => ({
    folder: path.join(root, folder),
    name: readFileSync(path.join(root, folder, "Cargo.toml"), "utf8").match(/^name = "(.*)"/m)[1],
  }));
}

export function testsOf(folder) {
  const found = [];
  const start = (file, directory, tests) => walk(file, [], directory, { exists: true, windows: false, tests }, found);
  const source = path.join(folder, "src");
  for (const name of ["lib.rs", "main.rs"]) if (existsSync(path.join(source, name))) start(path.join(source, name), source, false);
  for (const kind of ["src/bin", "tests"]) {
    const directory = path.join(folder, kind);
    if (existsSync(directory)) for (const name of readdirSync(directory)) if (name.endsWith(".rs")) start(path.join(directory, name), directory, kind === "tests");
  }
  return found;
}

const under = (name, entry) => entry.endsWith("::") ? `::${name}`.includes(`::${entry}`) : `::${name}`.endsWith(`::${entry}`);

// The chosen tests of each package, by package name.
export function windowsTests() {
  const packages = new Map(members().map(({ name, folder }) => [name, testsOf(folder)]));
  for (const line of readFileSync(path.join(root, "scripts/windows-required-tests.txt"), "utf8").split(/\r?\n/)) {
    const entry = line.trim();
    if (!entry || entry.startsWith("#")) continue;
    const named = [...packages.values()].flat().filter((test) => under(test.name, entry));
    if (named.length === 0) throw new Error(`scripts/windows-required-tests.txt names no test: ${entry}`);
    for (const test of named) test.chosen = true;
  }
  return packages;
}

// The fewest filters that choose every chosen test: a module's path stands for its tests when
// all of them are chosen.
export function filtersFor(tests) {
  const filters = new Set();
  for (const { name, chosen } of tests) {
    if (!chosen) continue;
    const parts = name.split("::");
    let filter = name;
    for (let depth = parts.length - 1; depth > 0; depth--) {
      const module = `${parts.slice(0, depth).join("::")}::`;
      if (tests.some((test) => test.name.startsWith(module) && !test.chosen)) break;
      filter = module;
    }
    filters.add(filter);
  }
  return [...filters].filter((filter) => ![...filters].some((other) => other !== filter && other.endsWith("::") && filter.startsWith(other)));
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const [what, ...rest] = process.argv.slice(2);
  const except = rest[0] === "--not";
  const asked = except ? rest.slice(1) : rest;
  const packages = windowsTests();
  const unknown = asked.filter((name) => !packages.has(name));
  if (!["names", "filters"].includes(what) || asked.length === 0 || unknown.length > 0) throw new Error(`usage: windows-tests.mjs names|filters [--not] PACKAGE...; unknown: ${unknown.join(" ")}`);
  const tests = [...packages].filter(([name]) => asked.includes(name) !== except).map(([, found]) => found);
  const lines = what === "names"
    ? tests.flat().filter(({ chosen, certain }) => chosen && certain).map(({ name }) => name)
    : tests.flatMap(filtersFor);
  const output = [...new Set(lines)].join("\n");
  // A Windows command line holds 32,767 characters.
  if (what === "filters" && output.length > 30_000) throw new Error(`the filters take ${output.length} characters; split the job by package`);
  console.log(output);
}
