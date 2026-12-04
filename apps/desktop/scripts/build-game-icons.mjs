// Rebuilds the fantasy icon library (T11) from curated.json and a copy of game-icons.net.
//
//   node scripts/build-game-icons.mjs --src <dir>
//
// <dir> is the "icons" folder of https://github.com/game-icons/icons (the same files as the
// zip on https://game-icons.net): one folder per artist, and license.txt. The script reads
// src/shared/ui/icons/game/curated.json and writes, next to it, icons.ts, credits.ts,
// ATTRIBUTION.md and LICENSE.txt, and the owner's contact sheet
// docs/design/icons/game-icons-sheet.html. The output is deterministic.
//
// A source icon is a black 512 x 512 square with the artwork in white on top. The build drops
// the square, keeps each white path's data exactly as drawn (no simplification) and leaves the
// colour to the page (`currentColor`, set by GameIcon). Any other markup in a source file stops
// the build: such an icon needs a look by hand first.

import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const desktopDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoDir = path.resolve(desktopDir, "..", "..");
const gameDir = path.join(desktopDir, "src", "shared", "ui", "icons", "game");
const sheetFile = path.join(repoDir, "docs", "design", "icons", "game-icons-sheet.html");

const SITE = { name: "game-icons.net", url: "https://game-icons.net" };
const LICENSE = { name: "CC BY 3.0", url: "https://creativecommons.org/licenses/by/3.0/" };
const PRINT_WIDTH = 100;

/**
 * The artists of the set, by folder, as its license.txt names them. A folder missing here (the
 * set's "badges" and "various-artists") has no credit line and cannot be used.
 */
const AUTHORS = {
  andymeneely: { name: "Andy Meneely", url: "http://www.se.rit.edu/~andy/" },
  aussiesim: { name: "Aussiesim", url: null },
  "carl-olsen": { name: "Carl Olsen", url: "https://twitter.com/unstoppableCarl" },
  "caro-asercion": { name: "Caro Asercion", url: null },
  cathelineau: { name: "Cathelineau", url: null },
  catsu: { name: "Catsu", url: null },
  darkzaitzev: { name: "DarkZaitzev", url: "http://darkzaitzev.deviantart.com" },
  delapouite: { name: "Delapouite", url: "http://delapouite.com" },
  faithtoken: { name: "Faithtoken", url: "http://fungustoken.deviantart.com" },
  felbrigg: { name: "Felbrigg", url: "http://blackdogofdoom.blogspot.co.uk" },
  generalace135: { name: "GeneralAce135", url: null },
  guard13007: { name: "Guard13007", url: "https://guard13007.com" },
  "heavenly-dog": { name: "HeavenlyDog", url: "http://www.gnomosygoblins.blogspot.com" },
  irongamer: { name: "Irongamer", url: "http://ecesisllc.wix.com/home" },
  "john-colburn": { name: "John Colburn", url: "http://ninmunanmu.com" },
  "john-redman": { name: "John Redman", url: "http://www.uniquedicetowers.com" },
  "kier-heyl": { name: "Kier Heyl", url: null },
  lorc: { name: "Lorc", url: "http://lorcblog.blogspot.com" },
  "lord-berandas": { name: "Lord Berandas", url: "http://berandas.deviantart.com" },
  lucasms: { name: "Lucas", url: null },
  "pepijn-poolman": { name: "Pepijn Poolman", url: null },
  "pierre-leducq": { name: "Pierre Leducq", url: null },
  priorblue: { name: "PriorBlue", url: null },
  quoting: { name: "Quoting", url: null },
  rihlsul: { name: "Rihlsul", url: null },
  sbed: { name: "Sbed", url: "http://opengameart.org/content/95-game-icons" },
  seregacthtuf: { name: "SeregaCthtuf", url: null },
  skoll: { name: "Skoll", url: null },
  sparker: { name: "Sparker", url: "http://citizenparker.com" },
  spencerdub: { name: "SpencerDub", url: null },
  starseeker: { name: "Starseeker", url: null },
  "viscious-speed": { name: "Viscious Speed", url: "http://viscious-speed.deviantart.com" },
  willdabeast: { name: "Willdabeast", url: "http://wjbstories.blogspot.com" },
  zajkonur: { name: "Zajkonur", url: null },
  zeromancer: { name: "Zeromancer", url: null },
};

function fail(message) {
  console.error(`build-game-icons: ${message}`);
  process.exit(1);
}

function sourceDirectory() {
  const flag = process.argv.indexOf("--src");
  const value = flag === -1 ? process.env.GAME_ICONS_SRC : process.argv[flag + 1];
  if (value === undefined || value === "") {
    fail('usage: node scripts/build-game-icons.mjs --src <the game-icons "icons" folder>');
  }
  return path.resolve(value);
}

// ---------------------------------------------------------------------------
// The curated list.

/**
 * An optional `frame` ([x, y, size]) is the box an icon is drawn in instead of 0 0 512 512:
 * for the few drawings that sit far off centre or fill much less of the box than the rest
 * (icon polish, 2026-12-04), so every icon has the same optical size and centre. The paths
 * stay the artist's own; only the viewBox moves.
 */
function validFrame(frame) {
  return Array.isArray(frame) && frame.length === 3 && frame.every(Number.isInteger) &&
    frame[2] >= 256 && frame[2] <= 512 && Math.abs(frame[0]) <= 256 && Math.abs(frame[1]) <= 256;
}

function viewBox(icon) {
  return icon.frame === undefined ? "0 0 512 512" : `${icon.frame.join(" ")} ${icon.frame[2]}`;
}

async function readCurated() {
  const curated = JSON.parse(await readFile(path.join(gameDir, "curated.json"), "utf8"));
  const errors = [];
  const categories = new Set(curated.categories.map((category) => category.id));
  const ids = new Set();
  for (const icon of curated.icons) {
    const label = `"${icon.id}"`;
    if (!/^[a-z0-9]+(-[a-z0-9]+)*$/u.test(icon.id)) errors.push(`${label}: id is not kebab-case`);
    if (ids.has(icon.id)) errors.push(`${label}: duplicate id`);
    ids.add(icon.id);
    if (!/^[a-z0-9-]+\/[a-z0-9-]+\.svg$/u.test(icon.source)) {
      errors.push(`${label}: bad source ${icon.source}`);
    }
    if (!categories.has(icon.category)) errors.push(`${label}: unknown category ${icon.category}`);
    if (icon.name.trim() === "") errors.push(`${label}: empty name`);
    if (icon.tags.length === 0) errors.push(`${label}: no tags`);
    for (const tag of icon.tags) {
      if (!/^[a-z0-9-]+$/u.test(tag)) errors.push(`${label}: tag "${tag}" is not lowercase ASCII`);
    }
    if (new Set(icon.tags).size !== icon.tags.length) errors.push(`${label}: duplicate tags`);
    if (icon.frame !== undefined && !validFrame(icon.frame)) errors.push(`${label}: bad frame`);
  }
  for (const category of curated.categories) {
    if (!curated.icons.some((icon) => icon.category === category.id)) {
      errors.push(`category ${category.id} has no icons`);
    }
  }
  if (errors.length > 0) fail(`curated.json is not valid:\n  ${errors.join("\n  ")}`);
  return curated;
}

// ---------------------------------------------------------------------------
// Reading a source icon.

const SVG_OPEN = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512">';
const BACKGROUND = '<path d="M0 0h512v512H0z"/>';

/** The `d` of every foreground path of a source file; anything unexpected stops the build. */
function foregroundPaths(svg, source) {
  const text = svg.trim();
  if (!text.startsWith(SVG_OPEN + BACKGROUND) || !text.endsWith("</svg>")) {
    fail(`${source}: not a 512 x 512 icon with a plain background square`);
  }
  const body = text.slice(SVG_OPEN.length + BACKGROUND.length, -"</svg>".length);
  const paths = [...body.matchAll(/<path fill="#fff" d="([^"]+)"\/>/gu)];
  if (paths.length === 0 || paths.map((match) => match[0]).join("") !== body) {
    fail(`${source}: the artwork is not made of plain white paths`);
  }
  return paths.map((match) => match[1]);
}

async function readIcons(srcDir, curated) {
  const icons = [];
  for (const entry of curated.icons) {
    const folder = entry.source.split("/")[0];
    const author = AUTHORS[folder];
    if (author === undefined) {
      fail(`${entry.source}: the set's license.txt has no credit line for "${folder}"`);
    }
    let svg;
    try {
      svg = await readFile(path.join(srcDir, entry.source), "utf8");
    } catch {
      fail(`${entry.source}: not found in ${srcDir}`);
    }
    icons.push({ ...entry, author: author.name, paths: foregroundPaths(svg, entry.source) });
  }
  return icons;
}

// ---------------------------------------------------------------------------
// Formatting helpers.

/** `items` as string literals, filled into lines of at most PRINT_WIDTH columns. */
function fillStrings(items, indent) {
  const lines = [];
  let line = indent;
  for (const item of items) {
    const piece = `${JSON.stringify(item)},`;
    if (line !== indent && line.length + 1 + piece.length > PRINT_WIDTH) {
      lines.push(line);
      line = indent + piece;
    } else {
      line += line === indent ? piece : ` ${piece}`;
    }
  }
  lines.push(line);
  return lines.join("\n");
}

function tsStringArray(key, items, indent) {
  const inline = `${indent}${key}: [${items.map((item) => JSON.stringify(item)).join(", ")}],`;
  if (inline.length <= PRINT_WIDTH) return inline;
  return `${indent}${key}: [\n${fillStrings(items, `${indent}  `)}\n${indent}],`;
}

function escapeHtml(text) {
  return text
    .replace(/&/gu, "&amp;")
    .replace(/</gu, "&lt;")
    .replace(/>/gu, "&gt;")
    .replace(/"/gu, "&quot;");
}

/** The artists of `icons`, most icons first, then by name. */
function authorTally(icons) {
  const counts = new Map();
  for (const icon of icons) counts.set(icon.author, (counts.get(icon.author) ?? 0) + 1);
  return [...counts.entries()]
    .map(([name, count]) => ({ name, count }))
    .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name, "en"));
}

// ---------------------------------------------------------------------------
// The generated files.

const GENERATED = [
  "Generated by scripts/build-game-icons.mjs from curated.json. Do not edit by hand:",
  "change the list and run the script again.",
];

function iconsModule(icons) {
  const entries = icons.map((icon) =>
    [
      `  ${JSON.stringify(icon.id)}: {`,
      `    name: ${JSON.stringify(icon.name)},`,
      `    category: ${JSON.stringify(icon.category)},`,
      tsStringArray("tags", icon.tags, "    "),
      `    author: ${JSON.stringify(icon.author)},`,
      ...(icon.frame === undefined ? [] : [`    viewBox: ${JSON.stringify(viewBox(icon))},`]),
      "    paths: [",
      ...icon.paths.map((d) => `      ${JSON.stringify(d)},`),
      "    ],",
      "  },",
    ].join("\n"),
  );
  return [
    ...GENERATED.map((line) => `// ${line}`),
    "// The artwork is by the artists named in credits.ts (CC BY 3.0); the paths are theirs.",
    "",
    'import type { GameIconRegistry } from "./types";',
    "",
    "export const GAME_ICONS: GameIconRegistry = {",
    ...entries,
    "};",
    "",
  ].join("\n");
}

function creditsModule(icons) {
  const authors = authorTally(icons).map(
    (author) => `  { name: ${JSON.stringify(author.name)}, count: ${author.count} },`,
  );
  return [
    ...GENERATED.map((line) => `// ${line}`),
    "",
    'import type { GameIconAuthor } from "./types";',
    "",
    "/** Where the library comes from and its license: the words of About's credit line. */",
    "export const GAME_ICONS_CREDIT = {",
    `  site: ${JSON.stringify(SITE.name)},`,
    `  siteUrl: ${JSON.stringify(SITE.url)},`,
    `  license: ${JSON.stringify(LICENSE.name)},`,
    `  licenseUrl: ${JSON.stringify(LICENSE.url)},`,
    "} as const;",
    "",
    "/** The artists of the icons in `icons.ts`, most icons first. */",
    "export const GAME_ICON_AUTHORS: readonly GameIconAuthor[] = [",
    ...authors,
    "];",
    "",
  ].join("\n");
}

function attributionDocument(icons, curated) {
  const urls = new Map(Object.values(AUTHORS).map((author) => [author.name, author.url]));
  const rows = authorTally(icons).map(
    (author) => `| ${author.name} | ${author.count} | ${urls.get(author.name) ?? ""} |`,
  );
  return [
    "# Fantasy icons: attribution",
    "",
    `The ${icons.length} icons in this library come from [${SITE.name}](${SITE.url}). They are`,
    `licensed under Creative Commons Attribution 3.0 (${LICENSE.name}, ${LICENSE.url}).`,
    "`LICENSE.txt` is the notice that ships with the set. Please keep the credit",
    "\"Icons made by {artist}\": the About screen lists the artists (`credits.ts`).",
    "",
    "## Changes",
    "",
    "The shapes are the artists' own, unchanged. Each icon lost its black background square, and",
    "its foreground is filled with the current text colour (`currentColor`) instead of white, so",
    "the icon takes the colour of the place it sits in.",
    "",
    "## Artists",
    "",
    "| Artist | Icons | Page (as the set lists it) |",
    "| --- | --- | --- |",
    ...rows,
    "",
    "## Maintaining the list",
    "",
    "`curated.json` lists the chosen icons: the source file in the set, the id, the category, the",
    "name and the search words (English, then Turkish without diacritics). To change the library,",
    "edit it and run `node scripts/build-game-icons.mjs --src <the set's \"icons\" folder>` in",
    "`apps/desktop`. The script rewrites `icons.ts`, `credits.ts`, this file, `LICENSE.txt`",
    "and the contact sheet `docs/design/icons/game-icons-sheet.html`.",
    "",
    `Categories: ${curated.categories.map((category) => category.title).join(", ")}.`,
    "",
  ].join("\n");
}

const SHEET_STYLE = `
:root { --page: #eef0f4; --ink: #15181e; --muted: #5b6270; --line: #d3d8e0; }
* { box-sizing: border-box; }
body { margin: 0; background: var(--page); color: var(--ink);
  font: 14px/1.5 system-ui, "Segoe UI", sans-serif; }
header, main, footer { max-width: 1200px; margin: 0 auto; padding: 24px 20px; }
h1 { margin: 0 0 4px; font-size: 24px; }
header p, footer p { margin: 4px 0; color: var(--muted); max-width: 72ch; }
nav { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 16px; }
nav a { padding: 4px 12px; border: 1px solid var(--line); border-radius: 999px;
  background: #fff; color: inherit; text-decoration: none; }
nav a span { margin-inline-start: 6px; color: var(--muted); }
section { margin-block: 32px; scroll-margin-top: 16px; }
h2 { display: flex; align-items: baseline; gap: 8px; margin: 0 0 12px; font-size: 18px; }
h2 span { color: var(--muted); font-size: 13px; font-weight: 400; }
.grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(176px, 1fr)); gap: 12px; }
figure { margin: 0; }
.tiles { display: grid; grid-template-columns: 1fr 1fr; overflow: hidden;
  border: 1px solid var(--line); border-radius: 10px; }
.tile { display: flex; align-items: center; justify-content: center; gap: 10px;
  padding: 12px 6px; }
.tile.light { background: #ffffff; color: #1a1d24; }
.tile.dark { background: #12151b; color: #e9edf5; }
.tile svg { display: block; fill: currentColor; }
figcaption { margin-top: 6px; overflow-wrap: anywhere;
  font: 12px/1.3 ui-monospace, "Cascadia Mono", Consolas, monospace; }
figcaption small { display: block; color: var(--muted);
  font-family: system-ui, "Segoe UI", sans-serif; }
`;

function contactSheet(icons, curated) {
  const symbols = icons.map((icon) => {
    const paths = icon.paths.map((d) => `<path d="${d}"/>`).join("");
    return `<symbol id="icon-${icon.id}" viewBox="${viewBox(icon)}">${paths}</symbol>`;
  });
  const membersOf = (category) => icons.filter((icon) => icon.category === category.id);
  const navigation = curated.categories.map((category) => {
    const title = escapeHtml(category.title);
    return `<a href="#${category.id}">${title}<span>${membersOf(category).length}</span></a>`;
  });
  const glyph = (icon, size) =>
    `<svg width="${size}" height="${size}"><use href="#icon-${icon.id}"/></svg>`;
  const tile = (icon, scheme) =>
    `<span class="tile ${scheme}">${glyph(icon, 48)}${glyph(icon, 20)}</span>`;
  const figure = (icon) =>
    `<figure><div class="tiles">${tile(icon, "light")}${tile(icon, "dark")}</div>` +
    `<figcaption>${icon.id}<small>${escapeHtml(icon.name)} - ${escapeHtml(icon.author)}` +
    "</small></figcaption></figure>";
  const sections = curated.categories.map((category) => {
    const members = membersOf(category);
    return [
      `<section id="${category.id}">`,
      `<h2>${escapeHtml(category.title)} <span>${members.length}</span></h2>`,
      `<div class="grid">\n${members.map(figure).join("\n")}\n</div>`,
      "</section>",
    ].join("\n");
  });
  const artists = authorTally(icons)
    .map((author) => author.name)
    .join(", ");
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Fantasy icons: contact sheet</title>
<style>${SHEET_STYLE}</style>
</head>
<body>
<svg width="0" height="0" style="position: absolute" aria-hidden="true">
${symbols.join("\n")}
</svg>
<header>
<h1>Fantasy icons</h1>
<p>${icons.length} icons from <a href="${SITE.url}">${SITE.name}</a>, ${LICENSE.name}. Each is
shown at 48 px and at 20 px, on a light and on a dark tile, under its id.</p>
<nav>
${navigation.join("\n")}
</nav>
</header>
<main>
${sections.join("\n")}
</main>
<footer>
<p>Icons made by ${escapeHtml(artists)}. Generated by scripts/build-game-icons.mjs from
curated.json.</p>
</footer>
</body>
</html>
`;
}

// ---------------------------------------------------------------------------

async function main() {
  const srcDir = sourceDirectory();
  const curated = await readCurated();
  const icons = await readIcons(srcDir, curated);
  const notice = await readFile(path.join(srcDir, "license.txt"), "utf8");
  const license = notice.replace(/\r\n/gu, "\n");

  await mkdir(path.dirname(sheetFile), { recursive: true });
  await Promise.all([
    writeFile(path.join(gameDir, "icons.ts"), iconsModule(icons)),
    writeFile(path.join(gameDir, "credits.ts"), creditsModule(icons)),
    writeFile(path.join(gameDir, "ATTRIBUTION.md"), attributionDocument(icons, curated)),
    writeFile(path.join(gameDir, "LICENSE.txt"), license),
    writeFile(sheetFile, contactSheet(icons, curated)),
  ]);
  console.log(
    `build-game-icons: ${icons.length} icons, ${curated.categories.length} categories, ` +
      `${authorTally(icons).length} artists`,
  );
}

await main();
