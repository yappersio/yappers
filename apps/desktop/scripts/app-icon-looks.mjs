// The per-look app icon sources (lane app-icon, 2026-11-19): one full-bleed,
// rounded, macOS, Android foreground and Android monochrome SVG per look,
// composed from the look's own brand mark and the colour tokens in
// src/styles/tokens/looks/<look>.css. Only geometry lives here; every colour
// comes from the look file, so a token change regenerates the icon. The
// default look (sky-light) is not composed: its sources are the approved
// root app-icon*.svg files, which keeps today's icon byte-identical.
import { createHash } from "node:crypto";

export const LOOK_IDS = [
  "sky-light",
  "sky-dark",
  "night-dark",
  "lens-light",
  "lens-dark",
  "horizon-dark",
  "pixel-light",
  "pixel-dark",
  "relay-dark",
  "terminal-dark",
];

/** The look whose icon is the approved default icon. */
export const DEFAULT_LOOK = "sky-light";

/** The five SVG sources every look needs; sky-light reads the root files. */
export const SOURCE_FILES = [
  "app-icon.svg",
  "app-icon-macos.svg",
  "app-icon-ios.svg",
  "app-icon-android-foreground.svg",
  "app-icon-android-monochrome.svg",
];

const VECTOR_BODY =
  "M18.39 67.57C21.17 87.37 14 104 8 118Q28 108 43.02 99.09A40 40 0 1 0 18.39 67.57Z";
const VECTOR_BEAK_UP = "M90.77 39.06L96 58L124 50Z";
const VECTOR_BEAK_LOW = "M96 61L96.64 72.35L118 66Z";
const VECTOR_STARS = [
  "M40 44Q40 50 46 50Q40 50 40 56Q40 50 34 50Q40 50 40 44Z",
  "M31 71.2Q31 75 34.8 75Q31 75 31 78.8Q31 75 27.2 75Q31 75 31 71.2Z",
  "M55 82.8Q55 87 59.2 87Q55 87 55 91.2Q55 87 50.8 87Q55 87 55 82.8Z",
  "M70 67.2Q70 70 72.8 70Q70 70 70 72.8Q70 70 67.2 70Q70 70 70 67.2Z",
];
const HORIZON_GLINT = [
  "M21.42 54.22A37.4 37.4 0 0 1 75.56 28.98",
  "M33.96 33.35A37.4 37.4 0 0 1 50.22 25.42",
];

const PIXEL_BODY =
  "M5 2h5v1h-5zM4 3h1v1h-1zM7 3h4v1h-4zM3 4h1v1h-1zM5 4h7v1h-7zM2 5h1v1h-1zM4 5h5v1h-5zM10 5h2v1h-2zM2 6h10v1h-10zM2 7h10v1h-10zM2 8h10v1h-10zM2 9h9v1h-9zM2 10h8v1h-8zM2 11h6v1h-6zM1 12h5v1h-5zM1 13h3v1h-3zM0 14h2v1h-2zM0 15h1v1h-1z";
const PIXEL_SHADE =
  "M12 5h1v1h-1zM12 6h1v1h-1zM12 7h1v1h-1zM12 8h1v1h-1zM11 9h2v1h-2zM10 10h2v1h-2zM8 11h3v1h-3zM6 12h4v1h-4z";
const PIXEL_HIGHLIGHT = "M5 3h2v1h-2zM4 4h1v1h-1zM3 5h1v1h-1z";
const PIXEL_BEAK = "M12 4h1v1h-1zM13 5h3v1h-3zM13 6h2v1h-2zM13 8h2v1h-2z";

const TERMINAL_TAIL =
  "M4 12h8v6h-2v1H8v1H6v1H4v1H2v1H1v1H0v-3h1v-3h1v-3h1v-2h1z";
const TERMINAL_BODY =
  "M9 2h6v1h3v2h2v2h4v1h-4v2h3v1h-3v3h-1v2h-2v2H9v-1H6v-2H4v-3H3V8h1V6h1V4h2V3h2zM15 6h2v2h-2z";

/** The mark a look draws: the shared vector bird, its night/horizon extras, pixel or 1-bit. */
function markFor(look) {
  if (look === "pixel-light" || look === "pixel-dark") return "pixel";
  if (look === "terminal-dark") return "terminal";
  if (look === "night-dark") return "night";
  if (look === "horizon-dark") return "horizon";
  return "vector";
}

function readTokens(css) {
  const tokens = {};
  for (const match of css.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)) {
    tokens[match[1]] = match[2].trim();
  }
  return tokens;
}

function resolveToken(tokens, name, depth = 0) {
  if (depth > 12) return undefined;
  const value = tokens[name];
  if (value === undefined) return undefined;
  return value.replace(/var\((--[\w-]+)(?:,\s*([^)]+))?\)/g, (_, inner, fallback) => {
    const resolved = resolveToken(tokens, inner, depth + 1);
    return resolved ?? fallback?.trim() ?? "";
  });
}

function channel(value) {
  const hex = value.replace("#", "");
  return Number.parseInt(hex.length === 3 ? hex.split("").map((c) => c + c).join("") : hex, 16);
}

function luminance(colour) {
  if (!/^#[0-9a-f]{3}([0-9a-f]{3})?$/i.test(colour)) return null;
  const rgb = channel(colour);
  const parts = [16, 8, 0].map((shift) => ((rgb >> shift) & 0xff) / 255);
  const linear = parts.map((part) => (part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4));
  return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2];
}

/** WCAG contrast, or 0 when either value is not an opaque hex colour. */
function contrast(a, b) {
  const [la, lb] = [luminance(a), luminance(b)];
  if (la === null || lb === null) return 0;
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

function concrete(value) {
  return value !== undefined && /^#[0-9a-f]{3}([0-9a-f]{3})?$/i.test(value) ? value : null;
}

/** The colours an icon draws with: background plus the look's own logo palette. */
export function iconColours(css) {
  const tokens = readTokens(css);
  const read = (name) => concrete(resolveToken(tokens, name));
  const background = read("--hub-bg-window") ?? "#101114";
  const accent = read("--hub-accent") ?? "#ffffff";
  const logoBody = read("--hub-logo-body") ?? accent;
  const logoBeak = read("--hub-logo-beak") ?? accent;
  const body = contrast(logoBody, background) >= 3 ? logoBody : accent;
  const beak = contrast(logoBeak, background) >= 2 ? logoBeak : accent;
  const gradient = ["--hub-logo-gradient-start", "--hub-logo-gradient-mid", "--hub-logo-gradient-end"]
    .map(read)
    .filter((colour) => colour !== null && contrast(colour, background) >= 3);
  return {
    background,
    accent,
    body,
    beak,
    gradient: gradient.length === 3 ? gradient : null,
    shade: read("--hub-logo-shade") ?? body,
    highlight: read("--hub-logo-highlight") ?? accent,
  };
}

function gradientDef(colours, id) {
  if (colours.gradient === null) return "";
  return `<linearGradient id="${id}" x1="8" y1="22" x2="124" y2="118" gradientUnits="userSpaceOnUse">` +
    colours.gradient.map((colour, index) =>
      `<stop offset="${[0, 0.55, 1][index]}" stop-color="${colour}"/>`).join("") +
    "</linearGradient>";
}

function vectorMark(colours, kind) {
  const mask = `<mask id="eye" maskUnits="userSpaceOnUse" x="-20" y="-20" width="170" height="170">` +
    `<rect x="-20" y="-20" width="170" height="170" fill="#fff"/>` +
    `<circle cx="76" cy="48" r="6" fill="#000"/></mask>`;
  const stars = kind === "night" ? VECTOR_STARS.map((path) =>
    `<path fill="${colours.highlight}" d="${path}"/>`).join("") : "";
  const glint = kind === "horizon" ? HORIZON_GLINT.map((path) =>
    `<path fill="none" stroke="${colours.highlight}" stroke-width="2.4" stroke-linecap="round" d="${path}"/>`).join("") : "";
  return `<defs>${mask}${gradientDef(colours, "body")}</defs>` +
    `<g transform="translate(177.2 144.8) scale(5.4)">` +
    `<path fill="${colours.gradient === null ? colours.body : "url(#body)"}" mask="url(#eye)" d="${VECTOR_BODY}"/>` +
    `<path fill="${colours.beak}" d="${VECTOR_BEAK_UP}"/>` +
    `<path fill="${colours.beak}" d="${VECTOR_BEAK_LOW}"/>` +
    `${stars}${glint}</g>`;
}

function pixelMark(colours) {
  return `<g transform="translate(128 128) scale(48)" shape-rendering="crispEdges">` +
    `<path fill="${colours.body}" d="${PIXEL_BODY}"/>` +
    `<path fill="${colours.shade}" d="${PIXEL_SHADE}"/>` +
    `<path fill="${colours.highlight}" d="${PIXEL_HIGHLIGHT}"/>` +
    `<path fill="${colours.beak}" d="${PIXEL_BEAK}"/>` +
    `<rect fill="${colours.background}" x="9" y="5" width="1" height="1"/>` +
    "</g>";
}

function terminalMark(colours) {
  return `<g transform="translate(128 128) scale(24)" shape-rendering="crispEdges">` +
    `<path fill="${colours.body}" fill-rule="evenodd" d="${TERMINAL_BODY}"/>` +
    `<path fill="${colours.body}" d="${TERMINAL_TAIL}"/>` +
    "</g>";
}

function markSvg(look, colours) {
  const kind = markFor(look);
  if (kind === "pixel") return pixelMark(colours);
  if (kind === "terminal") return terminalMark(colours);
  return vectorMark(colours, kind);
}

function fullBleed(look, colours) {
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" role="img" aria-label="yappers · ${look}">` +
    `<rect width="1024" height="1024" fill="${colours.background}"/>${markSvg(look, colours)}</svg>\n`;
}

function rounded(look, colours) {
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" role="img" aria-label="yappers · ${look}">` +
    `<rect width="1024" height="1024" rx="228" fill="${colours.background}"/>${markSvg(look, colours)}</svg>\n`;
}

function macos(look, colours) {
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" role="img" aria-label="yappers · ${look}">` +
    `<rect x="100" y="100" width="824" height="824" rx="185" fill="${colours.background}"/>` +
    `<g transform="translate(100 100) scale(0.8046875)">${markSvg(look, colours)}</g></svg>\n`;
}

function androidMark(look, colours, monochrome) {
  const kind = markFor(look);
  const body = monochrome ? "#ffffff" : colours.body;
  const beak = monochrome ? "#ffffff" : colours.beak;
  let content;
  if (kind === "pixel") {
    content = `<g transform="translate(37 37) scale(2.4)" shape-rendering="crispEdges">` +
      `<path fill="${body}" d="${PIXEL_BODY}"/><path fill="${monochrome ? "#ffffff" : colours.shade}" d="${PIXEL_SHADE}"/>` +
      `<path fill="${monochrome ? "#ffffff" : colours.highlight}" d="${PIXEL_HIGHLIGHT}"/>` +
      `<path fill="${beak}" d="${PIXEL_BEAK}"/>` +
      (monochrome ? `<rect fill="#000" x="9" y="5" width="1" height="1"/>` : "") + "</g>";
  } else if (kind === "terminal") {
    content = `<g transform="translate(21.6 21.6) scale(2.025)" shape-rendering="crispEdges">` +
      `<path fill="${body}" fill-rule="evenodd" d="${TERMINAL_BODY}"/>` +
      `<path fill="${body}" d="${TERMINAL_TAIL}"/></g>`;
  } else {
    const mask = monochrome
      ? `<defs><mask id="eye" maskUnits="userSpaceOnUse" x="-20" y="-20" width="170" height="170">` +
        `<rect x="-20" y="-20" width="170" height="170" fill="#fff"/>` +
        `<circle cx="76" cy="48" r="6" fill="#000"/></mask></defs>`
      : "";
    const maskAttr = monochrome ? ` mask="url(#eye)"` : "";
    const stars = kind === "night" ? VECTOR_STARS.map((path) =>
      `<path fill="${monochrome ? "#ffffff" : colours.highlight}" d="${path}"/>`).join("") : "";
    const glint = kind === "horizon" ? HORIZON_GLINT.map((path) =>
      `<path fill="none" stroke="${monochrome ? "#ffffff" : colours.highlight}" stroke-width="2.4" stroke-linecap="round" d="${path}"/>`).join("") : "";
    content = `${mask}<g transform="translate(30.459375 28.18125) scale(0.3796875)">` +
      `<path fill="${body}"${maskAttr} d="${VECTOR_BODY}"/>` +
      `<path fill="${beak}"${maskAttr} d="${VECTOR_BEAK_UP}"/>` +
      `<path fill="${beak}"${maskAttr} d="${VECTOR_BEAK_LOW}"/>` +
      `${stars}${glint}</g>`;
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 108 108" role="img" aria-label="yappers · ${look}">${content}</svg>\n`;
}

/**
 * The five SVG sources of one look. `css` is the look's token file; sky-light
 * is the approved default and returns no files (its sources are the root
 * app-icon*.svg files, read by the generator instead of rewritten).
 */
export function buildLookIconSources(look, css) {
  if (!LOOK_IDS.includes(look)) throw new Error(`unknown look: ${look}`);
  if (look === DEFAULT_LOOK) return null;
  const colours = iconColours(css);
  return {
    "app-icon.svg": rounded(look, colours),
    "app-icon-macos.svg": macos(look, colours),
    "app-icon-ios.svg": fullBleed(look, colours),
    "app-icon-android-foreground.svg": androidMark(look, colours, false),
    "app-icon-android-monochrome.svg": androidMark(look, colours, true),
  };
}

/** The SHA-256 of a source set, in the fixed SOURCE_FILES order. */
export function sourceHash(files) {
  const hash = createHash("sha256");
  for (const name of SOURCE_FILES) {
    hash.update(name);
    hash.update("\0");
    hash.update(files[name] ?? "");
    hash.update("\0");
  }
  return hash.digest("hex");
}
