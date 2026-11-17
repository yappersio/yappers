// B1: a user theme is data only. It picks one built-in layout (`base`) in one
// scheme and may recolour any subset of the 157-name colour contract
// (design-system 3.3). Values are parsed by their declared type and written
// back canonically; nothing from a file reaches CSS as an unparsed string.
//
// The parser is deliberately small and closed: colours (hex, rgb/rgba,
// transparent, color-mix and known contract vars), paints (colours, gradients
// and none), shadows, percentages and the `color-scheme` keyword. It rejects
// `url(`, `attr(`, `image-set(`, unknown `var()` names, escapes, comments and
// every other function. The contrast pass is the normative Appendix A list
// (`contrastPairs.ts`): a theme that fails any floor is not installed.

import { evaluateContrastPairs, type LookTokens } from "./contrastPairs";
import {
  COLOUR_CONTRACT,
  COLOUR_TOKEN_NAMES,
  COLOUR_TOKEN_TYPE,
  type ColourTokenType,
} from "./colourContract";
import { EXPERIENCE_IDS, isLookId, LOOKS, type ExperienceId, type LookId, type Scheme } from "./experiences";

export const THEME_FORMAT = 1;
export const THEME_STORAGE_KEY = "hub.theme.v1";
/** A theme file's byte cap; the largest built-in is about 9 KB. */
export const THEME_MAX_BYTES = 16_384;
export const THEME_MAX_NAME = 64;
export const THEME_MAX_AUTHOR = 64;
export const THEME_MAX_VALUE = 512;

export type ThemeRadius = "base" | "square" | "soft";
export type ThemeType = "base" | "system" | "mono";

/** Closed structure choices; absent or `base` keeps the layout's own. */
export interface ThemeStructure {
  radius?: Exclude<ThemeRadius, "base">;
  type?: Exclude<ThemeType, "base">;
}

export interface ThemeFile {
  format: 1;
  name: string;
  author: string;
  base: ExperienceId;
  scheme: Scheme;
  /** Contract names (`--hub-…`) in contract order; `color-scheme` is optional. */
  colours: Readonly<Record<string, string>>;
  structure?: ThemeStructure;
}

export type ThemeErrorCode =
  | "size"
  | "json"
  | "shape"
  | "format"
  | "name"
  | "author"
  | "base"
  | "scheme"
  | "look"
  | "colours"
  | "empty"
  | "token"
  | "value"
  | "forbidden"
  | "contrast"
  | "cycle"
  | "structure";

export interface ThemeError {
  code: ThemeErrorCode;
  /** The contract token or structure key the error is about. */
  token?: string;
  /** The background token of a failed contrast pair. */
  target?: string;
  ratio?: number;
  floor?: number;
}

export type ThemeResult =
  | { ok: true; theme: ThemeFile }
  | { ok: false; error: ThemeError };

const STRUCTURE_KEYS = ["radius", "type"] as const;
const RADIUS_VALUES: readonly ThemeRadius[] = ["base", "square", "soft"];
const TYPE_VALUES: readonly ThemeType[] = ["base", "system", "mono"];

const TOKEN_SET = new Set(COLOUR_TOKEN_NAMES);

// ---------------------------------------------------------------------------
// Shape and metadata.

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value) &&
    (Object.getPrototypeOf(value) === Object.prototype || Object.getPrototypeOf(value) === null);
}

function hasExactKeys(record: Record<string, unknown>, required: readonly string[], optional: readonly string[] = []): boolean {
  const own = Object.keys(record);
  return required.every((key) => own.includes(key)) &&
    own.every((key) => required.includes(key) || optional.includes(key));
}

function cleanText(value: unknown, max: number): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (trimmed.length === 0 || trimmed.length > max) return null;
  // Names are data, not markup or layout: control characters and lone surrogates are out.
  if (
    /[\u0000-\u001f\u007f-\u009f\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff]/.test(trimmed) ||
    /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?:^|[^\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(trimmed)
  ) {
    return null;
  }
  return trimmed;
}

function isExperience(value: unknown): value is ExperienceId {
  return typeof value === "string" && (EXPERIENCE_IDS as readonly string[]).includes(value);
}

function isScheme(value: unknown): value is Scheme {
  return value === "light" || value === "dark";
}

/** Parse the file's shape and every value, without the contrast pass. */
export function parseTheme(value: unknown): ThemeResult {
  if (!isRecord(value) || !hasExactKeys(value, ["format", "name", "author", "base", "scheme", "colours"], ["structure"])) {
    return fail("shape");
  }
  if (value.format !== THEME_FORMAT) return fail("format");
  const name = cleanText(value.name, THEME_MAX_NAME);
  if (name === null) return fail("name");
  const author = cleanText(value.author, THEME_MAX_AUTHOR);
  if (author === null) return fail("author");
  if (!isExperience(value.base)) return fail("base");
  if (!isScheme(value.scheme)) return fail("scheme");
  if (!isLookId(`${value.base}-${value.scheme}`)) return fail("look");
  const structure = parseStructure(value.structure);
  if (structure instanceof ThemeFileError) return fail("structure", structure.token);
  if (!isRecord(value.colours)) return fail("colours");

  const keys = Object.keys(value.colours);
  if (keys.length > COLOUR_CONTRACT.length) return fail("colours");
  const colours: Record<string, string> = {};
  for (const token of COLOUR_TOKEN_NAMES) {
    if (!Object.prototype.hasOwnProperty.call(value.colours, token)) continue;
    const raw = value.colours[token];
    if (typeof raw !== "string") return fail("value", token);
    if (raw.length === 0 || raw.length > THEME_MAX_VALUE) return fail("value", token);
    const type = COLOUR_TOKEN_TYPE[token];
    if (type === undefined) return fail("token", token);
    let parsed: string;
    try {
      parsed = parseTypedValue(type, raw, token === "color-scheme" ? value.scheme : undefined);
    } catch (error) {
      if (error instanceof ThemeValueError) return fail(error.code, token);
      throw error;
    }
    colours[token] = parsed;
  }
  for (const token of keys) {
    if (!Object.prototype.hasOwnProperty.call(COLOUR_TOKEN_TYPE, token)) return fail("token", token);
  }
  if (Object.keys(colours).length === 0 && structure === undefined) return fail("empty");

  return {
    ok: true,
    theme: {
      format: THEME_FORMAT,
      name,
      author,
      base: value.base,
      scheme: value.scheme,
      colours,
      ...(structure === undefined ? {} : { structure }),
    },
  };
}

function fail(code: ThemeErrorCode, token?: string, extra: Partial<ThemeError> = {}): ThemeResult {
  return { ok: false, error: { code, ...(token === undefined ? {} : { token }), ...extra } };
}

class ThemeValueError extends Error {
  constructor(readonly code: "value" | "forbidden", message: string) {
    super(message);
  }
}

class ThemeFileError {
  constructor(readonly token?: string) {}
}

function parseStructure(value: unknown): ThemeStructure | undefined | ThemeFileError {
  if (value === undefined) return undefined;
  if (!isRecord(value) || !hasExactKeys(value, [], STRUCTURE_KEYS)) return new ThemeFileError();
  let radius: ThemeStructure["radius"];
  let type: ThemeStructure["type"];
  if (value.radius !== undefined) {
    if (!RADIUS_VALUES.includes(value.radius as ThemeRadius)) return new ThemeFileError("radius");
    if (value.radius !== "base") radius = value.radius as ThemeStructure["radius"];
  }
  if (value.type !== undefined) {
    if (!TYPE_VALUES.includes(value.type as ThemeType)) return new ThemeFileError("type");
    if (value.type !== "base") type = value.type as ThemeStructure["type"];
  }
  if (radius === undefined && type === undefined) return undefined;
  return { ...(radius === undefined ? {} : { radius }), ...(type === undefined ? {} : { type }) };
}

// ---------------------------------------------------------------------------
// Typed values.

function parseTypedValue(type: ColourTokenType, raw: string, scheme: Scheme | undefined): string {
  const value = raw.trim();
  if (value.length === 0) throw new ThemeValueError("value", "empty value");
  if (!/^[\x20-\x7e]+$/.test(value)) throw new ThemeValueError("forbidden", "non-ASCII");
  if (/[\u0000-\u001f\u007f]/.test(value) || /[;{}<>\\!]/.test(value) || value.includes("/*") || value.includes("*/") || value.includes("@")) {
    throw new ThemeValueError("forbidden", "unsafe characters");
  }
  if (/\b(?:url|attr|image-set|element|expression|-moz-binding)\s*\(/i.test(value) || /javascript:/i.test(value)) {
    throw new ThemeValueError("forbidden", "forbidden function");
  }
  switch (type) {
    case "color":
      return parseColourValue(value, "color");
    case "paint":
      return parsePaintValue(value);
    case "shadow":
      return parseShadowValue(value);
    case "percentage":
      return parsePercentageValue(value);
    case "keyword":
      if (value !== "light" && value !== "dark") throw new ThemeValueError("value", "keyword");
      if (scheme !== undefined && value !== scheme) throw new ThemeValueError("value", "keyword scheme");
      return value;
  }
}

/** Splits at `separator` only outside parentheses; a comma needs a piece on both sides. */
function splitTopLevel(value: string, separator: "," | " "): string[] {
  const parts: string[] = [];
  let depth = 0;
  let current = "";
  let afterComma = false;
  for (const char of value) {
    if (char === "(") depth += 1;
    else if (char === ")") {
      depth -= 1;
      if (depth < 0) throw new ThemeValueError("value", "unbalanced");
    }
    if (depth === 0 && (separator === "," ? char === "," : /\s/.test(char))) {
      if (separator === "," && current.trim() === "") throw new ThemeValueError("value", "empty piece");
      if (current.trim() !== "") parts.push(current.trim());
      current = "";
      afterComma = separator === ",";
      continue;
    }
    current += char;
    afterComma = false;
  }
  if (depth !== 0) throw new ThemeValueError("value", "unbalanced");
  if (separator === "," && afterComma) throw new ThemeValueError("value", "empty piece");
  if (current.trim() !== "") parts.push(current.trim());
  return parts;
}

function requireNoEmptyPieces(value: string, separator: "," | " "): string[] {
  const parts = splitTopLevel(value, separator);
  if (parts.length === 0) throw new ThemeValueError("value", "empty");
  return parts;
}

const CONTRACT_VAR = /^var\(\s*(--hub-[a-z0-9-]+)\s*\)$/;

function parseContractVar(value: string, context: "color" | "paint" | "shadow"): string {
  const match = CONTRACT_VAR.exec(value);
  if (match === null) {
    if (/^var\(/.test(value)) throw new ThemeValueError("forbidden", "unknown var");
    throw new ThemeValueError("value", "not a colour");
  }
  const name = match[1];
  if (!TOKEN_SET.has(name)) throw new ThemeValueError("forbidden", "unknown var");
  const target = COLOUR_TOKEN_TYPE[name];
  const allowed = context === "color" ? ["color"] : context === "paint" ? ["color", "paint"] : ["shadow"];
  if (!allowed.includes(target)) throw new ThemeValueError("value", "incompatible var");
  return `var(${name})`;
}

function parseColourValue(value: string, context: "color" | "paint"): string {
  if (/^var\(/.test(value)) return parseContractVar(value, context);
  if (value === "transparent") return "transparent";

  const hex = /^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.exec(value);
  if (hex !== null) {
    let digits = hex[1].toLowerCase();
    if (digits.length === 3 || digits.length === 4) digits = [...digits].map((digit) => digit + digit).join("");
    return `#${digits}`;
  }

  const rgb = /^(rgba?)\((.*)\)$/i.exec(value);
  if (rgb !== null) return parseRgb(rgb[1].toLowerCase() === "rgba" ? "rgba" : "rgb", rgb[2]);

  const mix = /^color-mix\(\s*in srgb\s*,(.*)\)$/i.exec(value);
  if (mix !== null) return parseColorMix(mix[1]);

  throw new ThemeValueError("value", "not a colour");
}

function parseChannel(value: string, max: number): number {
  if (/%$/.test(value)) {
    const percent = Number(value.slice(0, -1));
    if (!Number.isFinite(percent) || percent < 0 || percent > 100) throw new ThemeValueError("value", "channel");
    return Math.round((percent / 100) * max);
  }
  const number = Number(value);
  if (!Number.isFinite(number) || number < 0 || number > max) throw new ThemeValueError("value", "channel");
  return Math.round(number);
}

function parseAlpha(value: string): number {
  if (/%$/.test(value)) {
    const percent = Number(value.slice(0, -1));
    if (!Number.isFinite(percent) || percent < 0 || percent > 100) throw new ThemeValueError("value", "alpha");
    return percent / 100;
  }
  const number = Number(value);
  if (!Number.isFinite(number) || number < 0 || number > 1) throw new ThemeValueError("value", "alpha");
  return number;
}

function alphaText(alpha: number): string {
  return String(Number(alpha.toFixed(3)));
}

function parseRgb(functionName: "rgb" | "rgba", body: string): string {
  const comma = body.includes(",");
  let channels: string[];
  let alpha = "1";
  if (comma) {
    const parts = splitTopLevel(body, ",");
    if (parts.length !== (functionName === "rgba" ? 4 : 3) && !(functionName === "rgb" && parts.length === 4)) {
      throw new ThemeValueError("value", "rgb channels");
    }
    channels = parts.slice(0, 3);
    if (parts[3] !== undefined) alpha = parts[3];
  } else {
    const spaces = splitTopLevel(body, " ");
    const slashAt = spaces.indexOf("/");
    if (slashAt >= 0) {
      if (slashAt !== 3 || spaces.length !== 5) throw new ThemeValueError("value", "rgb alpha");
      channels = spaces.slice(0, 3);
      alpha = spaces[4];
    } else {
      if (spaces.length !== 3) throw new ThemeValueError("value", "rgb channels");
      channels = spaces;
    }
  }
  const r = parseChannel(channels[0], 255);
  const g = parseChannel(channels[1], 255);
  const b = parseChannel(channels[2], 255);
  const a = parseAlpha(alpha);
  if (a >= 1) return `#${[r, g, b].map((channel) => channel.toString(16).padStart(2, "0")).join("")}`;
  return `rgba(${r}, ${g}, ${b}, ${alphaText(a)})`;
}

function parseColorMix(body: string): string {
  const parts = splitTopLevel(body, ",");
  if (parts.length !== 2) throw new ThemeValueError("value", "color-mix parts");
  const [first, second] = parts.map(parseMixPart);
  return `color-mix(in srgb, ${first.css}${first.weight === undefined ? "" : ` ${first.weight}`}, ${second.css}${second.weight === undefined ? "" : ` ${second.weight}`})`;
}

function parseMixPart(part: string): { css: string; weight?: string } {
  const pieces = splitTopLevel(part, " ");
  if (pieces.length === 0) throw new ThemeValueError("value", "color-mix part");
  const last = pieces[pieces.length - 1];
  let weight: string | undefined;
  if (/^\d+(?:\.\d+)?%$/.test(last)) {
    const percent = Number(last.slice(0, -1));
    if (!Number.isFinite(percent) || percent < 0 || percent > 100) throw new ThemeValueError("value", "color-mix weight");
    weight = `${Number(percent.toFixed(3))}%`;
    pieces.pop();
  } else if (last === "var(--hub-panel-opacity)") {
    weight = last;
    pieces.pop();
  }
  if (pieces.length === 0) throw new ThemeValueError("value", "color-mix colour");
  return { css: parseColourValue(pieces.join(" "), "color"), ...(weight === undefined ? {} : { weight }) };
}

const LENGTH = /^-?(?:\d+|\d*\.\d+)(?:px|em|rem|vw|vh|vmin|vmax|ch|%)$/;
const ANGLE = /^-?(?:\d+|\d*\.\d+)(?:deg|turn|rad|grad)$/;
const ZERO = /^0(?:\.0+)?$/;

function parsePositionToken(token: string): void {
  if (ZERO.test(token) || LENGTH.test(token) || ANGLE.test(token)) return;
  throw new ThemeValueError("value", "position");
}

function tryParseColourStop(part: string): string | null {
  try {
    const pieces = splitTopLevel(part, " ");
    if (pieces.length < 1 || pieces.length > 3) return null;
    const colour = parseColourValue(pieces[0], "color");
    for (const position of pieces.slice(1)) parsePositionToken(position);
    return [colour, ...pieces.slice(1)].join(" ");
  } catch (error) {
    if (error instanceof ThemeValueError) return null;
    throw error;
  }
}

function parseGradientPrelude(kind: "linear" | "radial" | "conic", part: string): string {
  const pieces = splitTopLevel(part, " ");
  if (pieces.length === 0) throw new ThemeValueError("value", "gradient prelude");
  if (kind === "linear") {
    if (pieces[0] === "to") {
      const sides = new Set(["left", "right", "top", "bottom"]);
      const direction = pieces.slice(1);
      if (direction.length < 1 || direction.length > 2 ||
          !direction.every((piece) => sides.has(piece)) || new Set(direction).size !== direction.length) {
        throw new ThemeValueError("value", "gradient prelude");
      }
      return pieces.join(" ");
    }
    if (pieces.length !== 1 || (!ANGLE.test(pieces[0]) && !ZERO.test(pieces[0]))) {
      throw new ThemeValueError("value", "gradient prelude");
    }
    return pieces[0];
  }
  if (kind === "radial") {
    const allowedWords = new Set([
      "circle", "ellipse", "closest-side", "closest-corner", "farthest-side", "farthest-corner",
      "contain", "cover", "at", "center", "left", "right", "top", "bottom",
    ]);
    for (const piece of pieces) {
      if (allowedWords.has(piece)) continue;
      parsePositionToken(piece);
    }
    return pieces.join(" ");
  }
  const allowedWords = new Set([
    "from", "at", "in", "srgb", "srgb-linear", "oklab", "oklch", "hsl", "hwb", "longer", "shorter",
    "increasing", "decreasing", "center", "left", "right", "top", "bottom",
  ]);
  for (const piece of pieces) {
    if (allowedWords.has(piece)) continue;
    parsePositionToken(piece);
  }
  return pieces.join(" ");
}

function parseGradient(kind: "linear" | "radial" | "conic", repeating: boolean, args: string): string {
  const parts = splitTopLevel(args, ",");
  if (parts.length < 2) throw new ThemeValueError("value", "gradient stops");
  let prelude: string | undefined;
  let stops = parts;
  if (tryParseColourStop(parts[0]) === null) {
    prelude = parseGradientPrelude(kind, parts[0]);
    stops = parts.slice(1);
  }
  if (stops.length < 2) throw new ThemeValueError("value", "gradient stops");
  const parsedStops = stops.map((stop) => {
    const parsed = tryParseColourStop(stop);
    if (parsed === null) throw new ThemeValueError("value", "gradient stop");
    return parsed;
  });
  return `${repeating ? "repeating-" : ""}${kind}-gradient(${prelude === undefined ? "" : `${prelude}, `}${parsedStops.join(", ")})`;
}

function parsePaintValue(value: string): string {
  if (value === "none") return "none";
  const layers = requireNoEmptyPieces(value, ",");
  const parsed = layers.map((layer) => {
    const gradient = /^(repeating-)?(linear|radial|conic)-gradient\((.*)\)$/i.exec(layer);
    if (gradient !== null) {
      return parseGradient(
        gradient[2].toLowerCase() as "linear" | "radial" | "conic",
        gradient[1] !== undefined,
        gradient[3],
      );
    }
    return parseColourValue(layer, "paint");
  });
  if (parsed.includes("none")) throw new ThemeValueError("value", "none with a layer");
  return parsed.join(", ");
}

function parseShadowValue(value: string): string {
  if (value === "none") return "none";
  const shadows = requireNoEmptyPieces(value, ",");
  return shadows.map((shadow) => {
    const pieces = splitTopLevel(shadow, " ");
    let inset = false;
    if (pieces[0] === "inset") {
      inset = true;
      pieces.shift();
    }
    if (pieces.length < 3) throw new ThemeValueError("value", "shadow lengths");
    const colour = pieces.pop()!;
    const parsedColour = parseColourValue(colour, "color");
    if (pieces.length < 2 || pieces.length > 4) throw new ThemeValueError("value", "shadow lengths");
    const lengths = pieces.map((piece) => {
      if (ZERO.test(piece)) return "0";
      if (!LENGTH.test(piece)) throw new ThemeValueError("value", "shadow length");
      return piece;
    });
    return `${inset ? "inset " : ""}${lengths.join(" ")} ${parsedColour}`;
  }).join(", ");
}

function parsePercentageValue(value: string): string {
  const match = /^(\d+(?:\.\d+)?)%$/.exec(value);
  if (match === null) throw new ThemeValueError("value", "percentage");
  const percent = Number(match[1]);
  if (!Number.isFinite(percent) || percent < 0 || percent > 100) throw new ThemeValueError("value", "percentage");
  return `${Number(percent.toFixed(3))}%`;
}

// ---------------------------------------------------------------------------
// Contrast.

/** The base look's tokens with the theme's overrides in place (prefix-less keys). */
export function composeThemeTokens(base: LookTokens, theme: ThemeFile): LookTokens {
  const tokens: Record<string, string> = { ...base };
  for (const [name, value] of Object.entries(theme.colours)) {
    if (name === "color-scheme") continue;
    tokens[name.slice("--hub-".length)] = value;
  }
  return tokens;
}

/** The first reference cycle in a token map, or null. */
export function findTokenCycle(tokens: LookTokens): string | null {
  const visiting = new Set<string>();
  const done = new Set<string>();
  const visit = (name: string): string | null => {
    if (done.has(name)) return null;
    if (visiting.has(name)) return name;
    visiting.add(name);
    const value = tokens[name];
    if (value !== undefined) {
      for (const match of value.matchAll(/var\(\s*--hub-([a-z0-9-]+)\s*\)/g)) {
        const cycle = visit(match[1]);
        if (cycle !== null) return cycle;
      }
    }
    visiting.delete(name);
    done.add(name);
    return null;
  };
  for (const name of Object.keys(tokens)) {
    const cycle = visit(name);
    if (cycle !== null) return cycle;
  }
  return null;
}

/** Parse, compose with the base look, check cycles and every Appendix A floor. */
export function validateTheme(value: unknown, baseTokens: LookTokens): ThemeResult {
  const parsed = parseTheme(value);
  if (!parsed.ok) return parsed;
  const tokens = composeThemeTokens(baseTokens, parsed.theme);
  const cycle = findTokenCycle(tokens);
  if (cycle !== null) return fail("cycle", `--hub-${cycle}`);
  for (const result of evaluateContrastPairs(tokens)) {
    if (result.ratio !== null && result.ratio < result.floor) {
      return fail("contrast", result.fg, {
        target: result.bg,
        ratio: Number(result.ratio.toFixed(2)),
        floor: result.floor,
      });
    }
  }
  return parsed;
}

/** Validate a file's bytes; oversize input is refused before JSON.parse. */
export function validateThemeSource(source: string, baseTokens: LookTokens | (() => LookTokens)): ThemeResult {
  if (byteLength(source) > THEME_MAX_BYTES) return fail("size");
  let value: unknown;
  try {
    value = JSON.parse(source);
  } catch {
    return fail("json");
  }
  return validateTheme(value, typeof baseTokens === "function" ? baseTokens() : baseTokens);
}

export function byteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

// ---------------------------------------------------------------------------
// A theme made from the look on screen (export) and from a stored file.

/** Replaces every known `var()` (and an unknown one with its fallback) with a literal. */
export function concretizeValue(value: string, base: LookTokens, seen = new Set<string>()): string {
  let result = value.trim();
  for (let step = 0; step < 16; step += 1) {
    const fallback = /var\(\s*--(?!hub-)[a-z0-9-]+\s*,\s*([^()]+)\)/i.exec(result);
    if (fallback !== null) {
      result = `${result.slice(0, fallback.index)}${fallback[1].trim()}${result.slice(fallback.index + fallback[0].length)}`;
      continue;
    }
    const known = /var\(\s*--hub-([a-z0-9-]+)\s*\)/.exec(result);
    if (known === null) break;
    if (seen.has(known[1])) throw new ThemeValueError("value", "var cycle");
    const next = base[known[1]];
    if (next === undefined) throw new ThemeValueError("forbidden", "unknown var");
    seen.add(known[1]);
    const resolved = concretizeValue(next, base, seen);
    seen.delete(known[1]);
    result = `${result.slice(0, known.index)}${resolved}${result.slice(known.index + known[0].length)}`;
    continue;
  }
  if (/var\(/i.test(result)) throw new ThemeValueError("forbidden", "unresolved var");
  return result;
}

/**
 * A complete data theme for a built-in look: every colour token made literal,
 * so the file does not depend on another look's variables. `color-scheme` is
 * left out (`scheme` already carries it).
 */
export function themeFromLook(
  look: LookId,
  base: LookTokens,
  name: string,
  author: string,
): ThemeFile {
  const info = LOOKS[look];
  const colours: Record<string, string> = {};
  for (const token of COLOUR_CONTRACT) {
    if (token.name === "color-scheme") continue;
    const short = token.name.slice("--hub-".length);
    const value = base[short];
    if (value === undefined) continue;
    try {
      const literal = concretizeValue(value, base);
      colours[token.name] = parseTypedValue(token.type, literal, undefined);
    } catch (error) {
      if (!(error instanceof ThemeValueError)) throw error;
      // A dynamic base value (a person colour or a Space accent with no literal
      // fallback) is not a theme value; the base look keeps providing it.
    }
  }
  return { format: THEME_FORMAT, name, author, base: info.experience, scheme: info.scheme, colours };
}

/** The file the user saves; two-space JSON, stable key order. */
export function serializeTheme(theme: ThemeFile): string {
  return `${JSON.stringify(theme, null, 2)}\n`;
}

/** A file name safe on Windows, macOS and Android. */
export function themeFileName(theme: Pick<ThemeFile, "name">): string {
  const slug = theme.name
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  return `yappers-theme-${slug === "" ? "theme" : slug}.json`;
}
