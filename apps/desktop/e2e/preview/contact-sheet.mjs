// Builds one static HTML contact sheet per scenario (section 6.3): every
// requested look side by side, one row per (route, locale, scale,
// viewport), so a package can eyeball every look for a screen in one page
// instead of opening dozens of PNGs. Written next to the screenshots
// `capture.mjs` already saved; never staged by commit-owned.mjs (the whole
// `out/` folder is gitignored).

import { writeFile } from "node:fs/promises";
import path from "node:path";

function escapeHtml(text) {
  return text.replace(/[&<>"]/gu, (char) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[char]);
}

/** `testCase.name` split back into its parts (see capture.mjs's `casesForScenario`), plus the look/scheme it names. */
function parseCaseName(name) {
  const [scenario, routeKey, lookScheme, locale, scaleTag, viewport] = name.split("--");
  const dash = lookScheme.lastIndexOf("-");
  return {
    scenario,
    routeKey,
    look: lookScheme.slice(0, dash),
    scheme: lookScheme.slice(dash + 1),
    locale,
    scale: scaleTag,
    viewport,
  };
}

/**
 * `cases` are the `capture.mjs` cases already screenshotted for one
 * scenario, all sharing `outDir` (where their PNGs and this sheet land).
 * Rows group everything but the look; columns are every look that appears.
 */
export async function buildContactSheet({ scenario, cases, outDir }) {
  const parsed = cases.map((testCase) => ({ ...parseCaseName(testCase.name), file: `${testCase.name}.png` }));
  const looks = [...new Set(parsed.map((entry) => entry.look))].sort();
  const rowKey = (entry) => [entry.routeKey, entry.locale, entry.scale, entry.viewport].join("|");
  const rows = new Map();
  for (const entry of parsed) {
    const key = rowKey(entry);
    const row = rows.get(key) ?? { routeKey: entry.routeKey, locale: entry.locale, scale: entry.scale, viewport: entry.viewport, byLook: new Map() };
    row.byLook.set(entry.look, entry.file);
    rows.set(key, row);
  }

  const tableRows = [...rows.values()]
    .map((row) => {
      const cells = looks
        .map((look) => {
          const file = row.byLook.get(look);
          return `<td>${
            file
              ? `<a href="${escapeHtml(file)}"><img src="${escapeHtml(file)}" loading="lazy" alt="${escapeHtml(
                  `${scenario} ${row.routeKey} ${look}`,
                )}"></a>`
              : "&ndash;"
          }</td>`;
        })
        .join("");
      return `<tr><th>${escapeHtml(row.routeKey)}<br><small>${escapeHtml(
        [row.locale, row.scale, row.viewport].join(" / "),
      )}</small></th>${cells}</tr>`;
    })
    .join("\n");

  const header = looks.map((look) => `<th>${escapeHtml(look)}</th>`).join("");
  const html = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>${escapeHtml(scenario)} contact sheet</title>
<style>
  body { font: 14px system-ui, sans-serif; background: #1b1b1f; color: #e8e8ec; margin: 16px; }
  table { border-collapse: collapse; width: 100%; }
  th, td { border: 1px solid #3a3a42; padding: 6px; text-align: left; vertical-align: top; }
  img { max-width: 220px; display: block; }
  h1 { font-size: 18px; }
</style>
</head>
<body>
<h1>${escapeHtml(scenario)}</h1>
<table>
<thead><tr><th>route / locale / scale / viewport</th>${header}</tr></thead>
<tbody>
${tableRows}
</tbody>
</table>
</body>
</html>
`;

  await writeFile(path.join(outDir, `${scenario}--contact-sheet.html`), html, "utf8");
}
