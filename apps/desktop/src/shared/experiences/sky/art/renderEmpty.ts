// Open Sky's empty-state art (design-system 11.8): one motif per family, in
// the art palette of the look, on a 200-unit square scaled to the size
// (inline 48, panel 96, page 200 px). Round windows onto a soft sky, cel
// clouds from the cumulus generator, paper planes, benches, kites. No words:
// the empty state's title and description are DOM text (11.1).

import type { EmptyArtKind } from "../../../theme/decorSlots";
import type { LookId } from "../../../theme/experiences";
import { PAL_DAY, PAL_DUSK, cumulus, idSource, xorshiftRng, type IdSource } from "./clouds";

const EMPTY_PX = { inline: 48, panel: 96, page: 200 } as const;

interface EmptyInk {
  skyTop: string;
  skyLow: string;
  ring: string;
  line: string;
  accent: string;
  terra: string;
  paper: string;
  sun: string;
  ground: string;
}

const DAY_INK: EmptyInk = {
  skyTop: "#7aaae4",
  skyLow: "#d3e3f7",
  ring: "#ffffff",
  line: "#8a96a9",
  accent: "#2f6fc0",
  terra: "#b5452a",
  paper: "#fffdf8",
  sun: "#fff4d2",
  ground: "#e3d4b3",
};

const DUSK_INK: EmptyInk = {
  skyTop: "#2a2d6c",
  skyLow: "#e0907f",
  ring: "#d3e3f7",
  line: "#8e9eb6",
  accent: "#7aaae4",
  terra: "#ec9270",
  paper: "#fcf8ef",
  sun: "#fff4d6",
  ground: "#3a3f7a",
};

/** A round window onto the sky at (cx, cy), radius r, with a cloud inside unless `clouds` is false. */
function placeWindow(ids: IdSource, ink: EmptyInk, cx: number, cy: number, r: number, clouds: boolean, dusk: boolean): string {
  const sky = ids.next();
  const clip = ids.next();
  let svg =
    `<defs><linearGradient id="${sky}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${ink.skyTop}"/>` +
    `<stop offset="1" stop-color="${ink.skyLow}"/></linearGradient>` +
    `<clipPath id="${clip}"><circle cx="${cx}" cy="${cy}" r="${r}"/></clipPath></defs>` +
    `<circle cx="${cx}" cy="${cy}" r="${r}" fill="url(#${sky})"/>`;
  if (clouds) {
    svg += `<g clip-path="url(#${clip})">${cumulus(ids, xorshiftRng(Math.round(cx * 7 + cy)), {
      x: cx + r * 0.2,
      y: cy + r * 0.45,
      w: r * 1.6,
      h: r * 0.7,
      n: 12,
      rMin: r * 0.12,
      rMax: r * 0.3,
      palette: dusk ? PAL_DUSK : PAL_DAY,
    })}</g>`;
  }
  svg += `<circle cx="${cx}" cy="${cy}" r="${r}" fill="none" stroke="${ink.ring}" stroke-width="${Math.max(3, r * 0.1)}"/>`;
  return svg;
}

function dottedLine(ink: EmptyInk, x1: number, y1: number, x2: number, y2: number): string {
  return `<path d="M${x1} ${y1} Q${(x1 + x2) / 2} ${Math.min(y1, y2) - 26} ${x2} ${y2}" fill="none" stroke="${ink.line}" stroke-width="4" stroke-linecap="round" stroke-dasharray="0 11"/>`;
}

function plane(ink: EmptyInk, x: number, y: number, scale: number): string {
  return `<g transform="translate(${x} ${y}) scale(${scale})"><path d="M0 0 L40 14 L0 28 L8 14 Z" fill="${ink.paper}" stroke="${ink.accent}" stroke-width="2.5" stroke-linejoin="round"/><path d="M8 14 L40 14" stroke="${ink.accent}" stroke-width="2"/></g>`;
}

function motif(kind: EmptyArtKind, ink: EmptyInk, dusk: boolean): string {
  const ids = idSource("se");
  switch (kind) {
    case "no-spaces":
    case "no-channels":
    case "pick-space":
      // An empty round window over clouds, a paper plane waiting on its sill.
      return (
        placeWindow(ids, ink, 100, 88, 62, true, dusk) +
        `<rect x="44" y="154" width="112" height="10" rx="5" fill="${ink.ground}"/>` +
        plane(ink, 118, 128, 0.8)
      );
    case "no-messages-dm":
      // Two round windows joined by a dotted flight line.
      return placeWindow(ids, ink, 52, 112, 36, true, dusk) + placeWindow(ids, ink, 148, 112, 36, true, dusk) + dottedLine(ink, 88, 104, 112, 104);
    case "voice-empty":
      return (
        placeWindow(ids, ink, 48, 108, 30, true, dusk) +
        placeWindow(ids, ink, 152, 108, 30, true, dusk) +
        `<path d="M88 100v16 M100 92v32 M112 100v16" fill="none" ` +
        `stroke="${ink.accent}" stroke-width="4" stroke-linecap="round"/>`
      );
    case "blank-canvas":
      return (
        `<path d="M100 24v136 M76 176l24-40 24 40" fill="none" ` +
        `stroke="${ink.terra}" stroke-width="6" stroke-linecap="round"/>` +
        placeWindow(ids, ink, 100, 88, 54, true, dusk) +
        `<rect x="40" y="144" width="120" height="8" rx="4" fill="${ink.ground}"/>` +
        plane(ink, 122, 124, 0.7)
      );
    case "no-friends":
    case "no-requests":
    case "no-ignored":
    case "no-blocked":
      // A bench under a tree with room for two.
      return (
        `<circle cx="64" cy="70" r="38" fill="${ink.accent}" fill-opacity=".35"/>` +
        `<circle cx="84" cy="58" r="30" fill="${ink.accent}" fill-opacity=".45"/>` +
        `<rect x="68" y="80" width="8" height="84" rx="3" fill="${ink.terra}"/>` +
        `<rect x="92" y="126" width="84" height="8" rx="4" fill="${ink.terra}"/>` +
        `<rect x="92" y="110" width="84" height="6" rx="3" fill="${ink.terra}" fill-opacity=".8"/>` +
        `<rect x="98" y="134" width="6" height="30" fill="${ink.terra}"/><rect x="164" y="134" width="6" height="30" fill="${ink.terra}"/>` +
        `<rect x="24" y="164" width="160" height="6" rx="3" fill="${ink.ground}"/>`
      );
    case "no-results":
      return (
        placeWindow(ids, ink, 88, 82, 44, true, dusk) +
        `<path d="M120 114l38 38" stroke="${ink.terra}" stroke-width="12" ` +
        `stroke-linecap="round"/>` +
        `<circle cx="88" cy="82" r="44" fill="none" ` +
        `stroke="${ink.accent}" stroke-width="6"/>`
      );
    case "no-activity":
    case "nothing-needs-you":
      // Clear sky, one cloud, a sun.
      return (
        `<circle cx="136" cy="62" r="26" fill="${ink.sun}"/>` +
        cumulus(ids, xorshiftRng(3), { x: 84, y: 128, w: 110, h: 46, n: 16, rMin: 10, rMax: 22, palette: dusk ? PAL_DUSK : PAL_DAY })
      );
    case "history-pending":
      // A kite waiting for wind.
      return (
        `<path d="M120 40 L146 70 L120 108 L94 70 Z" fill="${ink.terra}"/>` +
        `<path d="M120 40 L120 108 M94 70 L146 70" stroke="${ink.paper}" stroke-width="3"/>` +
        `<path d="M120 108 C 110 130, 132 142, 116 162 S 96 176, 72 170" fill="none" stroke="${ink.line}" stroke-width="3" stroke-linecap="round"/>` +
        `<rect x="40" y="170" width="120" height="6" rx="3" fill="${ink.ground}"/>`
      );
    case "only-this-device":
      // One window, a dotted line to an empty window.
      return (
        placeWindow(ids, ink, 56, 108, 38, true, dusk) +
        dottedLine(ink, 94, 100, 110, 100) +
        `<circle cx="148" cy="108" r="36" fill="none" stroke="${ink.line}" stroke-width="4" stroke-dasharray="6 8"/>`
      );
    case "offline":
    case "error":
    case "not-found":
      // Clouds drawn across a window.
      return (
        placeWindow(ids, ink, 100, 96, 64, false, dusk) +
        cumulus(ids, xorshiftRng(9), { x: 100, y: 118, w: 170, h: 72, n: 22, rMin: 14, rMax: 30, palette: dusk ? PAL_DUSK : PAL_DAY })
      );
  }
}

export function renderEmpty(kind: EmptyArtKind, look: LookId, size: "inline" | "panel" | "page"): string {
  const dusk = look === "sky-dark";
  const px = EMPTY_PX[size];
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 200 200">${motif(kind, dusk ? DUSK_INK : DAY_INK, dusk)}</svg>`;
}
