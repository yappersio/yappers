// The pinned Twemoji drawings as files: one SVG per emoji, generated from the
// same @iconify-json/twemoji data the old graphics worker embedded. The Vite
// plugin serves a file in dev and emits it in a build, so a page loads only the
// drawings it shows and no script heap holds the whole collection.
//
// The file name is the normalized hexcode `emojiGraphics.ts` computes for a
// character, so the browser can ask for exactly that drawing.

import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const collection = require("@iconify-json/twemoji/icons.json");
const characters = require("@iconify-json/twemoji/chars.json");

export const EMOJI_GRAPHICS_URL_PREFIX = "/emoji/";
export const EMOJI_GRAPHICS_MODULE = "virtual:emoji-graphics";

/** The same normalization as `shared/emoji/emojiUnicode.ts`; a test compares them. */
export function normalizedHexcode(hexcode) {
  return hexcode.toUpperCase().split("-").filter((point) => point !== "FE0F")
    .map((point) => parseInt(point, 16).toString(16).toUpperCase().padStart(4, "0")).join("-");
}

/** Every drawing of the pinned collection, by normalized hexcode. */
export function buildEmojiGraphics() {
  const graphics = new Map();
  const seen = new Set();
  function resolve(name) {
    if (seen.has(name)) throw new Error("Invalid Twemoji alias cycle");
    seen.add(name);
    const icon = collection.icons[name];
    if (icon !== undefined) {
      return { body: icon.body, width: icon.width ?? collection.width ?? 36,
        height: icon.height ?? collection.height ?? 36 };
    }
    const alias = collection.aliases?.[name];
    if (alias === undefined) return null;
    if (alias.rotate || alias.hFlip || alias.vFlip) throw new Error("Unexpected transformed Twemoji alias");
    return resolve(alias.parent);
  }
  for (const [hexcode, name] of Object.entries(characters)) {
    seen.clear();
    const icon = resolve(name);
    if (icon !== null) graphics.set(normalizedHexcode(hexcode), icon);
  }
  return graphics;
}

/** One standalone SVG document; ids stay local to the document an <img> loads. */
export function renderEmojiSvg(graphic) {
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${graphic.width} ${graphic.height}">${graphic.body}</svg>`;
}

function graphicsFiles() {
  const files = new Map();
  for (const [hex, graphic] of buildEmojiGraphics()) {
    files.set(`${EMOJI_GRAPHICS_URL_PREFIX}${hex}.svg`, renderEmojiSvg(graphic));
  }
  return files;
}

/** The dev middleware and the build emitter for the drawings; one source for both. */
export function emojiGraphicsPlugin() {
  const files = graphicsFiles();
  const hexes = [...files.keys()]
    .map((pathname) => pathname.slice(EMOJI_GRAPHICS_URL_PREFIX.length, -".svg".length))
    .sort();
  const virtualId = `\0${EMOJI_GRAPHICS_MODULE}`;
  return {
    name: "yappers-emoji-graphics",
    resolveId(id) {
      return id === EMOJI_GRAPHICS_MODULE ? virtualId : null;
    },
    load(id) {
      if (id !== virtualId) return null;
      return `export const EMOJI_GRAPHIC_HEXES = ${JSON.stringify(hexes)};\n`;
    },
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        if (request.method !== "GET" && request.method !== "HEAD") { next(); return; }
        const pathname = (request.url ?? "").split("?")[0];
        const source = files.get(pathname);
        if (source === undefined) { next(); return; }
        response.setHeader("Content-Type", "image/svg+xml; charset=utf-8");
        response.setHeader("Cache-Control", "public, max-age=86400");
        response.end(request.method === "HEAD" ? undefined : source);
      });
    },
    generateBundle() {
      for (const [pathname, source] of files) {
        this.emitFile({ type: "asset", fileName: pathname.slice(1), source });
      }
    },
  };
}
