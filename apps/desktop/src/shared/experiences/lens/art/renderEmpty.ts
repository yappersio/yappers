// Aperture's empty-state art (design-system 4.3, 11.8): small instruments
// in the mockup's materials -- lenses in a brushed metal ring with graphite
// glass, the nine-blade iris at some aperture, the red index dot, fine
// constellation lines and an engraved focus scale -- one motif per family
// of 11.8, the kind choosing its detail. Drawn in a 100 x 100 space and
// scaled to the size; no words.

import type { EmptyArtKind } from "../../../theme/decorSlots";
import type { LookId } from "../../../theme/experiences";
import { EMPTY_ART_FAMILY, EMPTY_ART_PX } from "../../../ui/art/emptyArtKinds";

const METAL_LIGHT = "#F7F7F4";
const METAL = "#C8C9C3";
const METAL_DARK = "#B3B4AE";
const GRAPHITE = "#17181B";
const BLADE = "#25262B";
const INK = "#9A9EA6";
const INDEX = "#E2231A";
const BLUE = "#2D5BD7";
const GREEN = "#1FA85A";
const AMBER = "#D08A12";
const SKY = "#5F9BEA";
const SKY_LOW = "#D8E8FB";

/** Every colour the empty art may use (tests check membership). */
export const LENS_EMPTY_COLOURS: ReadonlySet<string> = new Set([
  METAL_LIGHT,
  METAL,
  METAL_DARK,
  GRAPHITE,
  BLADE,
  INK,
  INDEX,
  BLUE,
  GREEN,
  AMBER,
  SKY,
  SKY_LOW,
  "#fff",
]);

const r2 = (value: number) => Math.round(value * 100) / 100;

/** The metal ring's gradient, defined once per picture. */
const DEFS =
  `<defs><linearGradient id="lens-empty-metal" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="${METAL_LIGHT}"/>` +
  `<stop offset=".45" stop-color="${METAL}"/><stop offset=".7" stop-color="${METAL_LIGHT}"/><stop offset="1" stop-color="${METAL_DARK}"/></linearGradient>` +
  `<linearGradient id="lens-empty-sky" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${SKY}"/><stop offset="1" stop-color="${SKY_LOW}"/></linearGradient></defs>`;

/**
 * The nine-blade iris inside a glass of radius `r` at `(cx, cy)`: the
 * opening is a regular polygon of circumradius `a * r`, each blade the
 * wedge beyond one side (the mockup's `irisPaths`, simplified to straight
 * outer edges clipped by the glass).
 */
function iris(cx: number, cy: number, r: number, a: number): string {
  if (a >= 1) return "";
  const count = 9;
  const rot = -0.35 + (1.16 - a) * 0.9;
  const opening: [number, number][] = [];
  for (let index = 0; index < count; index += 1) {
    const angle = rot + (index * 2 * Math.PI) / count;
    opening.push([cx + a * r * Math.cos(angle), cy + a * r * Math.sin(angle)]);
  }
  const outer = opening.map(([x, y]) => [cx + ((x - cx) / (a * r)) * r * 1.4, cy + ((y - cy) / (a * r)) * r * 1.4]);
  let blades = "";
  for (let index = 0; index < count; index += 1) {
    const [x0, y0] = opening[index];
    const [x1, y1] = opening[(index + 1) % count];
    const [x2, y2] = outer[(index + 1) % count];
    const [x3, y3] = outer[index];
    blades += `M${r2(x0)} ${r2(y0)}L${r2(x1)} ${r2(y1)}L${r2(x2)} ${r2(y2)}L${r2(x3)} ${r2(y3)}Z`;
  }
  const edge = `M${opening.map(([x, y]) => `${r2(x)} ${r2(y)}`).join("L")}Z`;
  const clip = `lens-empty-clip-${cx}-${cy}`;
  return (
    `<clipPath id="${clip}"><circle cx="${cx}" cy="${cy}" r="${r}"/></clipPath>` +
    `<g clip-path="url(#${clip})"><path d="${blades}" fill="${BLADE}"/><path d="${edge}" fill="none" stroke="${METAL_LIGHT}" stroke-opacity=".34" stroke-width=".8"/></g>`
  );
}

/** A lens: metal ring, graphite glass with `inner` drawn in it, a glass highlight. */
function lens(cx: number, cy: number, r: number, inner = "", index = false): string {
  const ring = Math.max(1.5, r * 0.09);
  return (
    `<circle cx="${cx}" cy="${cy}" r="${r}" fill="url(#lens-empty-metal)"/>` +
    `<circle cx="${cx}" cy="${cy}" r="${r2(r - ring)}" fill="${GRAPHITE}"/>` +
    inner +
    `<ellipse cx="${r2(cx - r * 0.3)}" cy="${r2(cy - r * 0.42)}" rx="${r2(r * 0.42)}" ry="${r2(r * 0.22)}" fill="#fff" opacity=".18"/>` +
    (index ? `<circle cx="${cx}" cy="${r2(cy + r + 5)}" r="2" fill="${INDEX}"/>` : "")
  );
}

/** An open glass onto a soft sky. */
function sky(cx: number, cy: number, r: number): string {
  return `<circle cx="${cx}" cy="${cy}" r="${r}" fill="url(#lens-empty-sky)"/>`;
}

function line(x1: number, y1: number, x2: number, y2: number, colour = INK, dashed = false): string {
  return `<path d="M${x1} ${y1}L${x2} ${y2}" stroke="${colour}" stroke-width="1.2"${dashed ? ' stroke-dasharray="3 3"' : ""}/>`;
}

function place(kind: EmptyArtKind): string {
  if (kind === "pick-space") {
    return lens(24, 50, 12, iris(24, 50, 10.9, 0.5)) + lens(50, 50, 15, sky(50, 50, 13.6), true) + lens(76, 50, 12, iris(76, 50, 10.9, 0.5));
  }
  if (kind === "no-channels") return lens(50, 46, 26, sky(50, 46, 23.6) + iris(50, 46, 23.6, 0.62), true);
  return `<circle cx="50" cy="50" r="26" fill="none" stroke="${INK}" stroke-width="1.5" stroke-dasharray="4 4"/><path d="M44 50h12M50 44v12" stroke="${INK}" stroke-width="2" stroke-linecap="round"/>`;
}

function start(kind: EmptyArtKind): string {
  if (kind === "voice-empty") {
    return (
      lens(50, 50, 22, sky(50, 50, 20)) +
      `<path d="M20 38a36 36 0 0 0 0 24M80 38a36 36 0 0 1 0 24" fill="none" stroke="${GREEN}" stroke-width="2" stroke-linecap="round"/>`
    );
  }
  if (kind === "blank-canvas") {
    return `<rect x="16" y="38" width="68" height="24" rx="12" fill="url(#lens-empty-metal)"/><rect x="18" y="40" width="64" height="20" rx="10" fill="url(#lens-empty-sky)"/>`;
  }
  return lens(50, 48, 26, sky(50, 48, 23.6) + iris(50, 48, 23.6, 0.9), true);
}

function people(kind: EmptyArtKind): string {
  const link =
    kind === "no-blocked"
      ? line(38, 50, 62, 50) + `<path d="M44 58l12-16" stroke="${INDEX}" stroke-width="2.5" stroke-linecap="round"/>`
      : line(38, 50, 62, 50, kind === "no-requests" ? BLUE : INK, kind !== "no-friends");
  return link + lens(26, 50, 12, sky(26, 50, 10.9)) + lens(74, 50, 12, kind === "no-ignored" ? iris(74, 50, 10.9, 0.3) : sky(74, 50, 10.9));
}

/** The engraved focus scale with the red index at `at` (0 to 1). */
function scale(at: number): string {
  let ticks = "";
  for (let index = 0; index <= 12; index += 1) ticks += `M${22 + index * 4.67} 70v${index % 3 === 0 ? -8 : -4}`;
  return `<path d="${ticks}" stroke="${INK}" stroke-width="1.2" stroke-linecap="round"/><circle cx="${r2(22 + at * 56)}" cy="76" r="2" fill="${INDEX}"/>`;
}

function nothing(kind: EmptyArtKind): string {
  if (kind === "nothing-needs-you") {
    return lens(50, 42, 22, sky(50, 42, 20)) + `<path d="M41 42l6 6l12-12" fill="none" stroke="${GREEN}" stroke-width="3" stroke-linecap="round"/>`;
  }
  if (kind === "no-results") return lens(50, 42, 22, iris(50, 42, 20, 0.35)) + scale(0.5);
  return lens(50, 40, 20, iris(50, 40, 18.2, 0.45)) + scale(0.15);
}

function waiting(): string {
  return lens(50, 44, 24, sky(50, 44, 21.8) + iris(50, 44, 21.8, 0.55)) + scale(0.62);
}

function devices(): string {
  return (
    line(50, 30, 28, 68) +
    line(50, 30, 72, 68) +
    line(28, 68, 72, 68, INK, true) +
    lens(50, 30, 12, sky(50, 30, 10.9), true) +
    lens(28, 68, 10, iris(28, 68, 9.1, 0.4)) +
    lens(72, 68, 10, iris(72, 68, 9.1, 0.4))
  );
}

function trouble(kind: EmptyArtKind): string {
  if (kind === "error") return lens(50, 48, 24, iris(50, 48, 21.8, 0.12)) + `<circle cx="50" cy="80" r="3" fill="${INDEX}"/>`;
  if (kind === "not-found") {
    return `<circle cx="50" cy="48" r="24" fill="none" stroke="${INK}" stroke-width="1.5" stroke-dasharray="4 4"/><circle cx="50" cy="80" r="2" fill="${INDEX}"/>`;
  }
  return lens(50, 48, 24, iris(50, 48, 21.8, 0.3)) + line(24, 80, 76, 80, AMBER, true);
}

function motif(kind: EmptyArtKind): string {
  switch (EMPTY_ART_FAMILY[kind]) {
    case "place":
      return place(kind);
    case "start":
      return start(kind);
    case "people":
      return people(kind);
    case "nothing":
      return nothing(kind);
    case "waiting":
      return waiting();
    case "devices":
      return devices();
    case "trouble":
      return trouble(kind);
  }
}

export function renderEmpty(kind: EmptyArtKind, _look: LookId, size: "inline" | "panel" | "page"): string {
  const px = EMPTY_ART_PX[size];
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 100 100">${DEFS}${motif(kind)}</svg>`;
}
