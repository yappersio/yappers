import postcss from "postcss";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
async function files(dir) {
  return (
    await Promise.all(
      (await readdir(dir, { withFileTypes: true })).map((entry) =>
        entry.isDirectory() ? files(path.join(dir, entry.name)) : path.join(dir, entry.name),
      ),
    )
  ).flat();
}
/** Geometry belongs to the shared recipe; callers configure sizes/colours, never duplicate polygons. */
export async function relayCutContract() {
  const sheets = [
    ...(await files("src/styles")),
    "src/shared/experiences/relay/mobile/mobile.css",
  ].filter((file) => file.endsWith(".css"));
  const issues = [];
  for (const file of sheets) {
    if (file.replaceAll("\\", "/").endsWith("tokens/recipes/relay-cut-corner.css")) continue;
    const root = postcss.parse(await readFile(file, "utf8"));
    root.walkDecls((declaration) => {
      if (!declaration.value.startsWith("polygon(")) return;
      const owners = [];
      for (let parent = declaration.parent; parent; parent = parent.parent)
        if (parent.type === "rule") owners.push(parent.selector);
      if (owners.join(" ").includes(".hub-exp-relay"))
        issues.push({ file, line: declaration.source.start.line, property: declaration.prop });
    });
  }
  return { checked: sheets.length, issues };
}
