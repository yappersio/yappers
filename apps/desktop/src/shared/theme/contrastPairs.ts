// The normative contrast pair list (design-system Appendix A) and the one
// method that measures it: WCAG 2 ratios from the look files' values, glass
// tints composited over their `-solid` twins, translucent fills composited
// over the surface they sit on, gradients checked at every stop, an edge
// given as a shadow contributing its colour, the worst combination counting.
// `tokenContrast.test.ts` asserts every pair in every look; theme packs use
// the exported helpers to check their palettes (person colours and Space
// accents used as text) against a look.

/** One family of pairs; token names are given without the `--hub-` prefix. */
export interface ContrastFamily {
  family: string;
  foregrounds: readonly string[];
  backgrounds: readonly string[];
  floor: 4.5 | 3;
  /** The foregrounds are alternatives: the pair passes when any one of them does. */
  alternatives?: boolean;
}

const BASE_SURFACES = [
  "surface-reading",
  "surface-nav",
  "surface-aside",
  "surface-overlay",
  "surface-raised",
  "surface-sunken",
  "surface-hover",
  "surface-nav-hover",
  "menu-item-hover",
] as const;

export const CONTRAST_PAIRS: readonly ContrastFamily[] = [
  {
    family: "Reading text on every base surface and hover fill",
    foregrounds: ["text-primary", "text-body", "text-secondary", "text-tertiary"],
    backgrounds: BASE_SURFACES,
    floor: 4.5,
  },
  {
    family: "Promoted text on pressed and selected fills",
    foregrounds: ["text-primary", "text-secondary"],
    backgrounds: ["surface-pressed", "surface-selected"],
    floor: 4.5,
  },
  {
    family: "Title-strip text on the chrome surface",
    foregrounds: ["text-on-chrome", "text-on-chrome-muted"],
    backgrounds: ["surface-chrome"],
    floor: 4.5,
  },
  {
    family: "Field text and placeholders",
    foregrounds: ["text-primary", "text-placeholder"],
    backgrounds: ["field-bg", "field-bg-hover"],
    floor: 4.5,
  },
  {
    family: "Links",
    foregrounds: ["text-link"],
    backgrounds: ["surface-reading", "surface-aside", "surface-overlay"],
    floor: 4.5,
  },
  {
    family: "Text on accent fills",
    foregrounds: ["text-on-accent"],
    backgrounds: ["accent", "accent-hover", "accent-pressed"],
    floor: 4.5,
  },
  {
    family: "Primary action",
    foregrounds: ["action-primary-fg"],
    backgrounds: ["action-primary-bg", "action-primary-bg-hover", "action-primary-bg-pressed"],
    floor: 4.5,
  },
  {
    family: "Primary action (disabled)",
    foregrounds: ["text-secondary"],
    backgrounds: ["action-idle-bg"],
    floor: 4.5,
  },
  {
    family: "Secondary action",
    foregrounds: ["action-secondary-fg"],
    backgrounds: ["action-secondary-bg", "action-secondary-bg-hover"],
    floor: 4.5,
  },
  {
    family: "Ghost action",
    foregrounds: ["action-ghost-fg"],
    backgrounds: ["surface-reading", "surface-nav", "surface-overlay", "action-ghost-bg-hover"],
    floor: 4.5,
  },
  {
    family: "Destructive fill (rest)",
    foregrounds: ["danger-fill-fg"],
    backgrounds: ["danger-fill"],
    floor: 4.5,
  },
  {
    family: "Destructive fill (hover)",
    foregrounds: ["danger-fill-hover-fg"],
    backgrounds: ["danger-fill-hover"],
    floor: 4.5,
  },
  ...(["info", "positive", "warning", "danger", "accent", "attention"] as const).map(
    (status): ContrastFamily => ({
      family: "Status inks on their soft fills and on reading",
      foregrounds: [`${status}-ink`],
      backgrounds: [`${status}-soft`, "surface-reading"],
      floor: 4.5,
    }),
  ),
  { family: "Badges", foregrounds: ["badge-fg"], backgrounds: ["badge-bg"], floor: 4.5 },
  {
    family: "Attention badges",
    foregrounds: ["badge-attention-fg"],
    backgrounds: ["badge-attention-bg"],
    floor: 4.5,
  },
  {
    family: "Voice panel text",
    foregrounds: ["voice-panel-fg", "voice-panel-fg-muted", "voice-panel-live"],
    backgrounds: ["voice-panel-bg"],
    floor: 4.5,
  },
  {
    family: "Voice connected text in rows and on the stage",
    foregrounds: ["voice-live"],
    backgrounds: ["surface-nav", "surface-reading", "surface-nav-hover"],
    floor: 4.5,
  },
  { family: "Tooltip", foregrounds: ["tooltip-fg"], backgrounds: ["tooltip-bg"], floor: 4.5 },
  { family: "Kbd", foregrounds: ["kbd-fg"], backgrounds: ["kbd-bg"], floor: 4.5 },
  {
    family: "Menu danger items",
    foregrounds: ["menu-danger-fg"],
    backgrounds: ["surface-overlay", "menu-item-hover"],
    floor: 4.5,
  },
  {
    family: "Author names (default colour)",
    foregrounds: ["author-color"],
    backgrounds: ["surface-reading"],
    floor: 4.5,
  },
  { family: "Search match", foregrounds: ["match-fg"], backgrounds: ["match-bg"], floor: 4.5 },
  {
    family: "Focus rings",
    foregrounds: ["focus-ring"],
    backgrounds: [
      "surface-reading",
      "surface-nav",
      "surface-aside",
      "surface-overlay",
      "surface-raised",
      "field-bg",
    ],
    floor: 3,
  },
  {
    family: "Focus ring on the chrome",
    foregrounds: ["focus-ring-on-chrome"],
    backgrounds: ["surface-chrome"],
    floor: 3,
  },
  {
    family: "Control boundaries: checkbox and radio outlines, the field edge",
    foregrounds: ["check-border"],
    backgrounds: ["surface-reading", "surface-overlay", "surface-nav", "surface-aside", "field-bg"],
    floor: 3,
  },
  {
    family: "Checked controls",
    foregrounds: ["check-on-bg"],
    backgrounds: ["surface-reading", "surface-overlay"],
    floor: 3,
  },
  {
    family: "Checked controls (mark)",
    foregrounds: ["check-on-fg"],
    backgrounds: ["check-on-bg"],
    floor: 3,
  },
  {
    family: "Switch track boundary",
    foregrounds: ["switch-edge"],
    backgrounds: ["surface-reading", "surface-overlay", "surface-nav"],
    floor: 3,
  },
  {
    family: "Switch on track",
    foregrounds: ["switch-track-on"],
    backgrounds: ["surface-reading", "surface-overlay"],
    floor: 3,
  },
  {
    family: "Switch on thumb",
    foregrounds: ["switch-thumb-on"],
    backgrounds: ["switch-track-on"],
    floor: 3,
  },
  { family: "Slider fill", foregrounds: ["slider-fill"], backgrounds: ["slider-track"], floor: 3 },
  {
    family: "Speaking ring",
    foregrounds: ["voice-speaking"],
    backgrounds: ["surface-reading", "surface-nav", "voice-panel-bg"],
    floor: 3,
  },
  {
    family: "Status glyphs",
    foregrounds: ["warning", "danger", "positive", "info"],
    backgrounds: ["surface-reading", "surface-nav"],
    floor: 3,
  },
  {
    family: "Voice panel danger glyphs",
    foregrounds: ["voice-panel-danger"],
    backgrounds: ["voice-panel-bg"],
    floor: 3,
  },
  {
    family: "Voice buttons",
    foregrounds: ["voice-button-fg"],
    backgrounds: ["voice-button-bg", "voice-button-bg-hover"],
    floor: 3,
  },
  {
    family: "Voice toggles on",
    foregrounds: ["voice-toggle-on-fg"],
    backgrounds: ["voice-toggle-on-bg"],
    floor: 3,
  },
  {
    family: "Delivery ticks",
    foregrounds: ["tick-pending", "tick-sent", "tick-delivered", "tick-failed"],
    backgrounds: ["surface-reading", "surface-hover"],
    floor: 3,
  },
  {
    family: "Path colours",
    foregrounds: ["link-direct", "link-relay", "link-mailbox", "link-unknown"],
    backgrounds: ["surface-reading", "surface-aside"],
    floor: 3,
  },
  {
    family: "Accent indicators",
    foregrounds: ["accent"],
    backgrounds: ["surface-reading", "surface-nav"],
    floor: 3,
  },
  { family: "Unread dots", foregrounds: ["badge-dot"], backgrounds: ["surface-nav"], floor: 3 },
  {
    family: "Editing ring and accent outlines",
    foregrounds: ["editing-ring", "line-accent"],
    backgrounds: ["surface-reading"],
    floor: 3,
  },
  {
    family: "Off switch thumb against its track",
    foregrounds: ["switch-thumb", "switch-edge"],
    backgrounds: ["switch-track"],
    floor: 3,
    alternatives: true,
  },
  {
    family: "Slider thumb against the surfaces",
    foregrounds: ["slider-thumb", "slider-thumb-edge"],
    backgrounds: ["surface-reading", "surface-overlay"],
    floor: 3,
    alternatives: true,
  },
];

/**
 * The surface a translucent fill sits on. Glass tints sit on their `-solid`
 * twins; a fill not listed sits on the reading surface; opaque surfaces and
 * anything still translucent end on `bg-window`.
 */
export const FILL_BASE: Readonly<Record<string, string>> = {
  "surface-chrome": "surface-chrome-solid",
  "surface-nav": "surface-nav-solid",
  "surface-reading": "surface-reading-solid",
  "surface-aside": "surface-aside-solid",
  "surface-overlay": "surface-overlay-solid",
  "surface-nav-hover": "surface-nav",
  "surface-pressed": "surface-nav",
  "surface-selected": "surface-nav",
  "menu-item-hover": "surface-overlay",
  "badge-bg": "surface-nav",
  "badge-attention-bg": "surface-nav",
  "badge-dot": "surface-nav",
  "voice-panel-bg": "surface-nav",
  "voice-button-bg": "voice-panel-bg",
  "voice-button-bg-hover": "voice-panel-bg",
  "voice-toggle-on-bg": "voice-panel-bg",
  "kbd-bg": "surface-overlay",
  "surface-chrome-solid": "bg-window",
  "surface-nav-solid": "bg-window",
  "surface-reading-solid": "bg-window",
  "surface-aside-solid": "bg-window",
  "surface-overlay-solid": "bg-window",
};

// ---------------------------------------------------------------------------
// Colour parsing and WCAG maths.

/** Straight (not premultiplied) sRGB with channels 0..255 and alpha 0..1. */
export interface Rgba {
  r: number;
  g: number;
  b: number;
  a: number;
}

export type LookTokens = Readonly<Record<string, string>>;

/** Reads a look file into `{ "bg-window": "#3e78c1", ... }` (names without `--hub-`). */
export function parseLookTokens(css: string): Record<string, string> {
  const tokens: Record<string, string> = {};
  const declaration = /--hub-([a-z0-9-]+)\s*:\s*([^;]+);/g;
  let match: RegExpExecArray | null;
  while ((match = declaration.exec(css)) !== null) tokens[match[1]] = match[2].trim();
  return tokens;
}

/** Splits on `separator` at parenthesis depth 0. */
function splitTopLevel(value: string, separator: "," | " "): string[] {
  const parts: string[] = [];
  let depth = 0;
  let current = "";
  for (const char of value) {
    if (char === "(") depth += 1;
    if (char === ")") depth -= 1;
    if (char === separator && depth === 0) {
      if (current.trim() !== "") parts.push(current.trim());
      current = "";
    } else {
      current += char;
    }
  }
  if (current.trim() !== "") parts.push(current.trim());
  return parts;
}

function resolveVar(value: string, tokens: LookTokens): string {
  const match = /^var\(\s*--([a-z0-9-]+)\s*(?:,\s*(.+))?\)$/.exec(value);
  if (match === null) return value;
  const [, name, fallback] = match;
  if (name.startsWith("hub-") && tokens[name.slice(4)] !== undefined) {
    return resolveVar(tokens[name.slice(4)], tokens);
  }
  if (fallback === undefined) throw new Error(`unresolved ${value}`);
  return resolveVar(fallback.trim(), tokens);
}

/** Parses one CSS colour: hex, rgb(a), `transparent`, `color-mix(in srgb, ...)` or a `var()`. */
export function parseColor(input: string, tokens: LookTokens = {}): Rgba | null {
  const value = resolveVar(input.trim(), tokens);
  if (value === "transparent") return { r: 0, g: 0, b: 0, a: 0 };
  const hex = /^#([0-9a-f]{3,8})$/i.exec(value);
  if (hex !== null) {
    let digits = hex[1];
    if (digits.length === 3 || digits.length === 4) {
      digits = [...digits].map((d) => d + d).join("");
    }
    if (digits.length !== 6 && digits.length !== 8) return null;
    const channel = (at: number) => parseInt(digits.slice(at, at + 2), 16);
    return {
      r: channel(0),
      g: channel(2),
      b: channel(4),
      a: digits.length === 8 ? channel(6) / 255 : 1,
    };
  }
  const rgb = /^rgba?\((.+)\)$/.exec(value);
  if (rgb !== null) {
    const parts = rgb[1].split(/[\s,/]+/).filter((part) => part !== "");
    if (parts.length < 3) return null;
    const alpha = parts[3] === undefined ? 1 : parseAlpha(parts[3]);
    return { r: Number(parts[0]), g: Number(parts[1]), b: Number(parts[2]), a: alpha };
  }
  const mix = /^color-mix\(\s*in srgb\s*,(.+)\)$/.exec(value);
  if (mix !== null) {
    const [first, second] = splitTopLevel(mix[1], ",").map((part) => parseMixPart(part, tokens));
    if (first === undefined || second === undefined) return null;
    const p1 = first.weight ?? (second.weight === undefined ? 0.5 : 1 - second.weight);
    const p2 = second.weight ?? 1 - p1;
    return mixSrgb(first.color, p1, second.color, p2);
  }
  return null;
}

function parseAlpha(part: string): number {
  return part.endsWith("%") ? Number(part.slice(0, -1)) / 100 : Number(part);
}

function parseMixPart(part: string, tokens: LookTokens): { color: Rgba; weight?: number } {
  const pieces = splitTopLevel(part, " ");
  const last = resolveVar(pieces[pieces.length - 1], tokens);
  const weighted = pieces.length > 1 && last.endsWith("%");
  const color = parseColor((weighted ? pieces.slice(0, -1) : pieces).join(" "), tokens);
  if (color === null) throw new Error(`colour ${part}`);
  return weighted ? { color, weight: Number(last.slice(0, -1)) / 100 } : { color };
}

/** color-mix in sRGB: premultiplied interpolation, as CSS Color 5 defines it. */
function mixSrgb(a: Rgba, pa: number, b: Rgba, pb: number): Rgba {
  const total = pa + pb;
  const wa = pa / total;
  const wb = pb / total;
  const alpha = a.a * wa + b.a * wb;
  if (alpha === 0) return { r: 0, g: 0, b: 0, a: 0 };
  const channel = (ca: number, cb: number) => (ca * a.a * wa + cb * b.a * wb) / alpha;
  const scale = total < 1 ? total : 1;
  return { r: channel(a.r, b.r), g: channel(a.g, b.g), b: channel(a.b, b.b), a: alpha * scale };
}

/** `top` over an opaque or translucent `bottom`. */
export function composite(top: Rgba, bottom: Rgba): Rgba {
  const a = top.a + bottom.a * (1 - top.a);
  if (a === 0) return { r: 0, g: 0, b: 0, a: 0 };
  const channel = (t: number, b: number) => (t * top.a + b * bottom.a * (1 - top.a)) / a;
  return { r: channel(top.r, bottom.r), g: channel(top.g, bottom.g), b: channel(top.b, bottom.b), a };
}

function gradientStops(args: string, tokens: LookTokens): Rgba[] {
  const stops: Rgba[] = [];
  for (const part of splitTopLevel(args, ",")) {
    const color = parseColor(splitTopLevel(part, " ")[0], tokens);
    if (color !== null) stops.push(color);
  }
  return stops;
}

/**
 * Every colour a paint can show, top layer first composited over the layers
 * below it. Gradients contribute every stop; a shadow contributes its colour;
 * `none` contributes nothing.
 */
export function paintColors(input: string, tokens: LookTokens = {}): Rgba[] {
  const value = resolveVar(input.trim(), tokens);
  if (value === "none") return [];
  const layers = splitTopLevel(value, ",");
  const gradient = /^(?:repeating-)?(?:linear|radial|conic)-gradient\((.+)\)$/;
  const isShadow = !gradient.test(layers[0]) && parseColor(layers[0], tokens) === null;
  if (isShadow) {
    // A shadow list: the colour of each shadow counts.
    return layers.flatMap((shadow) =>
      splitTopLevel(shadow, " ")
        .map((piece) => parseColor(piece, tokens))
        .filter((color): color is Rgba => color !== null),
    );
  }
  let below: Rgba[] | null = null;
  for (const layer of [...layers].reverse()) {
    const match = gradient.exec(layer);
    const colors = match !== null ? gradientStops(match[1], tokens) : [parseColor(layer, tokens)];
    const own = colors.filter((color): color is Rgba => color !== null);
    below = below === null ? own : own.flatMap((top) => below!.map((bottom) => composite(top, bottom)));
  }
  return below ?? [];
}

/** The opaque colours a background token can show once composited on what it sits on. */
export function backgroundColors(token: string, tokens: LookTokens, depth = 0): Rgba[] {
  const value = tokens[token];
  if (value === undefined) throw new Error(`missing token ${token}`);
  const own = paintColors(value, tokens);
  if (own.every((color) => color.a >= 1)) return own;
  if (depth > 6 || token === "bg-window") throw new Error(`no opaque base for ${token}`);
  const base = FILL_BASE[token] ?? "surface-reading";
  const below = backgroundColors(base, tokens, depth + 1);
  return own.flatMap((top) => below.map((bottom) => composite(top, bottom)));
}

function channelLuminance(channel: number): number {
  const c = channel / 255;
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}

export function relativeLuminance(color: Rgba): number {
  return (
    0.2126 * channelLuminance(color.r) +
    0.7152 * channelLuminance(color.g) +
    0.0722 * channelLuminance(color.b)
  );
}

/** WCAG 2 contrast of two colours; a translucent foreground is composited over `bg`. */
export function contrastRatio(fg: Rgba, bg: Rgba): number {
  const solid = fg.a >= 1 ? fg : composite(fg, bg);
  const a = relativeLuminance(solid);
  const b = relativeLuminance(bg);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

/** The worst ratio of a foreground token over a background token, or null when the foreground is `none`. */
export function tokenPairRatio(fg: string, bg: string, tokens: LookTokens): number | null {
  const foreground = tokens[fg];
  if (foreground === undefined) throw new Error(`missing token ${fg}`);
  const fgColors = paintColors(foreground, tokens);
  if (fgColors.length === 0) return null;
  const bgColors = backgroundColors(bg, tokens);
  let worst = Infinity;
  for (const f of fgColors) for (const b of bgColors) worst = Math.min(worst, contrastRatio(f, b));
  return worst;
}

/** Contrast of a raw colour (a palette entry) on a background token of a look. */
export function colorOnTokenRatio(color: string, bg: string, tokens: LookTokens): number {
  const fg = parseColor(color, tokens);
  if (fg === null) throw new Error(`colour ${color}`);
  return Math.min(...backgroundColors(bg, tokens).map((b) => contrastRatio(fg, b)));
}

export interface PairResult {
  family: string;
  fg: string;
  bg: string;
  floor: number;
  /** null: every foreground is `none` in this look (skipped). */
  ratio: number | null;
}

/** Every pair of the list in one look; alternatives count once per background. */
export function evaluateContrastPairs(tokens: LookTokens): PairResult[] {
  const results: PairResult[] = [];
  for (const family of CONTRAST_PAIRS) {
    for (const bg of family.backgrounds) {
      if (family.alternatives === true) {
        const ratios = family.foregrounds
          .map((fg) => tokenPairRatio(fg, bg, tokens))
          .filter((ratio): ratio is number => ratio !== null);
        results.push({
          family: family.family,
          fg: family.foregrounds.join(" or "),
          bg,
          floor: family.floor,
          ratio: ratios.length === 0 ? null : Math.max(...ratios),
        });
        continue;
      }
      for (const fg of family.foregrounds) {
        results.push({
          family: family.family,
          fg,
          bg,
          floor: family.floor,
          ratio: tokenPairRatio(fg, bg, tokens),
        });
      }
    }
  }
  return results;
}
