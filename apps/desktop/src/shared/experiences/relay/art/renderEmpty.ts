// Relay's empty-state art (design-system 4.6, 11.8): small poster
// schematics in the chrome's language -- corner brackets, chamfered doors,
// identicon squares, the link map's lime YOU square and amber relay diamond,
// seeded barcodes and hazard stripes -- one motif per family of 11.8, with
// the kind choosing its detail. Drawn in a 100 x 100 space and scaled to the
// size; no words.

import { EMPTY_ART_FAMILY, EMPTY_ART_PX } from "../../../ui/art/emptyArtKinds";
import { fnv1a32, mulberry32 } from "../../../ui/art/seed";
import type { EmptyArtKind } from "../../../theme/decorSlots";
import type { LookId } from "../../../theme/experiences";

const LIME = "#d4ff00";
const ORANGE = "#ff5a1f";
const AMBER = "#ffb224";
const GREY = "#878e81";
const RAISED = "#181b16";
const PRESSED = "#2b3027";
const INK = "#0c0d0b";

/** Every colour the empty art may use (tests check membership). */
export const RELAY_EMPTY_COLOURS: ReadonlySet<string> = new Set([LIME, ORANGE, AMBER, GREY, RAISED, PRESSED, INK]);

/** A chamfered rectangle (the cut at the top end corner), as a path. */
function door(x: number, y: number, w: number, h: number, cut: number): string {
  return `M${x} ${y}h${w - cut}l${cut} ${cut}v${h - cut}h${-w}Z`;
}

function brackets(): string {
  const d = "M6 16V6h10M84 6h10v10M94 84v10H84M16 94H6V84";
  return `<path d="${d}" fill="none" stroke="${LIME}" stroke-width="2"/>`;
}

/** Diagonal hazard stripes filling `x, y, w, h` (a clip keeps them inside). */
function hazard(x: number, y: number, w: number, h: number, colour: string): string {
  let stripes = "";
  for (let offset = -h; offset < w; offset += 7) stripes += `M${x + offset} ${y + h}l${h} ${-h}h3.5l${-h} ${h}Z`;
  // An id derived from the geometry: pictures inlined side by side never share a definition.
  const id = `relay-hazard-${fnv1a32(`${x},${y},${w},${h},${colour}`).toString(36)}`;
  return `<clipPath id="${id}"><rect x="${x}" y="${y}" width="${w}" height="${h}"/></clipPath><path clip-path="url(#${id})" d="${stripes}" fill="${colour}"/>`;
}

/** A seeded barcode across `x`..`x + w`. */
function barcode(seed: string, x: number, y: number, w: number, h: number): string {
  const random = mulberry32(fnv1a32(seed));
  let bars = "";
  let at = 0;
  while (at < w) {
    const width = 1 + Math.floor(random() * 3);
    if (at + width > w) break;
    bars += `M${x + at} ${y}h${width}v${h}h${-width}Z`;
    at += width + 1 + Math.floor(random() * 2.2);
  }
  return `<path d="${bars}" fill="${GREY}"/>`;
}

function you(cx: number, cy: number): string {
  return `<path d="M${cx - 7} ${cy - 7}h14v14h-14Z" fill="${LIME}"/><path d="M${cx - 2.5} ${cy - 2.5}h5v5h-5Z" fill="${INK}"/>`;
}

function place(kind: EmptyArtKind): string {
  let s = "";
  const doors = [18, 40, 62];
  doors.forEach((x, index) => {
    const active = kind === "pick-space" ? index === 1 : kind === "no-channels" && index === 0;
    s += `<path d="${door(x, 26, 20, 40, 5)}" fill="${RAISED}"/>`;
    s += `<path d="M${x} 26h15l5 5v7h-20Z" fill="${active ? LIME : PRESSED}"/>`;
  });
  if (kind === "no-spaces") s += `<path d="${door(40, 26, 20, 40, 5)}" fill="none" stroke="${LIME}" stroke-dasharray="3 3"/>`;
  return s + hazard(18, 74, 64, 6, LIME);
}

function start(kind: EmptyArtKind): string {
  if (kind === "voice-empty") {
    return (
      `<path d="M26 26h48v48h-48Z" fill="none" stroke="${PRESSED}" stroke-width="2"/>` +
      `<path d="M36 36h28v28h-28Z" fill="none" stroke="${GREY}" stroke-width="1.5" stroke-dasharray="3 3"/>` +
      you(50, 50)
    );
  }
  if (kind === "blank-canvas") {
    return `<path d="M20 20h60v60h-60Z" fill="${RAISED}"/>` + hazard(20, 74, 60, 6, LIME);
  }
  return (
    `<path d="${door(30, 30, 40, 40, 8)}" fill="${LIME}"/>` +
    `<path d="M44 40l-4 20M56 40l-4 20M38 46h22M36 54h22" stroke="${INK}" stroke-width="3"/>` +
    barcode(kind, 30, 76, 40, 8)
  );
}

function people(kind: EmptyArtKind): string {
  let s = `<path d="M22 42h16v16h-16Z" fill="${PRESSED}"/><path d="M62 42h16v16h-16Z" fill="${PRESSED}"/>`;
  s += `<path d="M26 46h3v3h-3ZM31 46h3v3h-3ZM28 51h3v3h-3ZM66 46h3v3h-3ZM71 51h3v3h-3ZM66 51h3v3h-3Z" fill="${GREY}"/>`;
  const stroke = kind === "no-requests" ? LIME : GREY;
  s += `<path d="M38 50h24" stroke="${stroke}" stroke-width="1.5" stroke-dasharray="3 3"/>`;
  if (kind === "no-blocked") s += `<path d="M44 58l12 -16" stroke="${ORANGE}" stroke-width="3"/>`;
  if (kind === "no-friends") s += you(50, 72);
  return s;
}

function nothing(kind: EmptyArtKind): string {
  let s = barcode(`relay-empty:${kind}`, 24, 30, 52, 18);
  if (kind === "nothing-needs-you") s += `<path d="M36 64l9 9l19 -19" fill="none" stroke="${LIME}" stroke-width="4"/>`;
  else if (kind === "no-results") {
    s += `<path d="M40 56h20v20h-20Z" fill="none" stroke="${GREY}" stroke-width="2"/><path d="M50 52v28M36 66h28" stroke="${LIME}" stroke-width="2"/>`;
  } else s += `<path d="M26 66h48" stroke="${PRESSED}" stroke-width="4"/><path d="M26 66h10" stroke="${LIME}" stroke-width="4"/>`;
  return s;
}

function waiting(): string {
  let lines = "";
  for (let y = 26; y < 62; y += 6) lines += `M26 ${y}h48v2h-48Z`;
  return `<path d="${lines}" fill="${PRESSED}"/><path d="M26 70h48v6h-48Z" fill="${RAISED}"/><path d="M26 70h20v6h-20Z" fill="${AMBER}"/>`;
}

function devices(): string {
  return (
    `<circle cx="50" cy="48" r="16" fill="none" stroke="${GREY}" stroke-dasharray="3 4"/>` +
    `<circle cx="50" cy="48" r="30" fill="none" stroke="${PRESSED}" stroke-dasharray="3 5"/>` +
    you(50, 48)
  );
}

function trouble(kind: EmptyArtKind): string {
  if (kind === "error") {
    return `<path d="${door(34, 30, 32, 40, 6)}" fill="${ORANGE}"/><path d="M42 42l16 16M58 42l-16 16" stroke="${INK}" stroke-width="4"/>`;
  }
  if (kind === "not-found") {
    return (
      `<path d="${door(34, 26, 32, 48, 6)}" fill="none" stroke="${GREY}" stroke-width="2" stroke-dasharray="4 3"/>` +
      `<path d="M71 26h3v48h-3Z" fill="${ORANGE}"/>`
    );
  }
  return (
    you(28, 62) +
    `<path d="M28 62L62 34" stroke="${AMBER}" stroke-width="1.5" stroke-dasharray="4 3"/>` +
    `<path d="M68 27l7 7l-7 7l-7 -7Z" fill="${INK}" stroke="${AMBER}" stroke-width="1.3"/>` +
    `<path d="M40 44l8 8M48 44l-8 8" stroke="${ORANGE}" stroke-width="2"/>`
  );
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
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 100 100">${brackets()}${motif(kind)}</svg>`;
}
