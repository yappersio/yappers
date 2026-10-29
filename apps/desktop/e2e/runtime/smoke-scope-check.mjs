// Static scope check for runtime smokes, which launch real clients as soon as they load and so
// cannot be imported by a test. It fails on a binding read before its declaration (TypeScript's
// checker) and on a local that shadows a module-level variable (a shadowed run flag once broke
// every run). Nothing is launched.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseAst } from "rolldown/parseAst";

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const smokes = process.argv.slice(2);
const defaults = ["notifications-runtime-smoke.mjs", "deep-links-runtime-smoke.mjs"];
const files = (smokes.length ? smokes : defaults).map((file) => path.resolve(desktop, "e2e", file));

/** "Used before its declaration" and "used before being assigned" from a checkJs pass. */
function temporalDeadZone() {
  const tsc = path.join(desktop, "node_modules/typescript/bin/tsc");
  const result = spawnSync(process.execPath, [
    tsc, "--ignoreConfig", "--noEmit", "--allowJs", "--checkJs", "--skipLibCheck",
    "--target", "es2022", "--module", "esnext", "--moduleResolution", "bundler",
    "--lib", "es2022,dom", ...files,
  ], { cwd: desktop, encoding: "utf8", windowsHide: true });
  assert.ok(result.status !== null && !result.error, `tsc did not run: ${result.error}`);
  // An options or config error would check nothing and so pass silently.
  assert.doesNotMatch(result.stdout, /error TS[56]\d{3}:/u, "tsc rejected its options");
  return result.stdout.split(/\r?\n/u).filter((line) => /error TS(2448|2454):/u.test(line));
}

function names(pattern, into = []) {
  if (!pattern) return into;
  if (pattern.type === "Identifier") into.push(pattern);
  else if (pattern.type === "AssignmentPattern") names(pattern.left, into);
  else if (pattern.type === "RestElement") names(pattern.argument, into);
  else if (pattern.type === "ArrayPattern") pattern.elements.forEach((item) => names(item, into));
  else if (pattern.type === "ObjectPattern") {
    for (const property of pattern.properties) names(property.value ?? property.argument, into);
  }
  return into;
}

/** Variables and parameters declared inside functions that reuse a module variable's name. */
async function shadowedModuleVariables(file) {
  const code = await readFile(file, "utf8");
  const program = parseAst(code);
  const module = new Set(
    program.body
      .filter((node) => node.type === "VariableDeclaration")
      .flatMap((node) => node.declarations.flatMap((declarator) => names(declarator.id)))
      .map((identifier) => identifier.name),
  );
  const line = (offset) => code.slice(0, offset).split("\n").length;
  const found = [];
  const visit = (node, nested) => {
    if (!node || typeof node.type !== "string") return;
    const fn = /Function/u.test(node.type);
    const declared = [
      ...(nested && node.type === "VariableDeclarator" ? names(node.id) : []),
      ...(fn ? node.params.flatMap((param) => names(param)) : []),
    ];
    for (const identifier of declared) {
      if (module.has(identifier.name)) {
        found.push(`${path.basename(file)}:${line(identifier.start)} shadows ${identifier.name}`);
      }
    }
    for (const value of Object.values(node)) {
      for (const child of Array.isArray(value) ? value : [value]) {
        if (child && typeof child === "object") visit(child, nested || fn);
      }
    }
  };
  visit(program, false);
  return found;
}

const problems = [
  ...temporalDeadZone(),
  ...(await Promise.all(files.map(shadowedModuleVariables))).flat(),
];
assert.deepEqual(problems, [], `runtime smoke scope problems:\n${problems.join("\n")}`);
console.log("Runtime smoke scope check passed (parsed only; nothing launched)");
