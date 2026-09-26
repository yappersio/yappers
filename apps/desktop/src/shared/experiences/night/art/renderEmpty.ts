// Night Transit empty-state art (design-system 11.8): transit motifs in the
// mockup's ink, neon and sodium -- platforms, departure boards of dashes,
// stations on a line, a train light. No words. Each kind takes its family's
// motif; the message chooser, no friends and the empty Canvas have their own.
// Raw colours are allowed here (plan 6.6).

import type { EmptyArtKind } from "../../../theme/decorSlots";
import type { LookId } from "../../../theme/experiences";
import { EMPTY_ART_FAMILY, EMPTY_ART_PX, type EmptyArtFamily } from "../../../ui/art/emptyArtKinds";

const INK = "#0B1122";
const INK_EDGE = "#22304F";
const NEON = "#45E3FF";
const SODIUM = "#FFA24C";
const DIM = "#7A88A8";
const WHITE = "#EEF3FF";

/** A departure board: a dark panel with rows of dashes; `lit` lights one blank row. */
function board(x: number, y: number, rows: number, lampOn: boolean, lit: number | null): string {
  let out = `<rect x="${x}" y="${y}" width="84" height="${16 + rows * 14}" rx="6" fill="${INK}" stroke="${INK_EDGE}" stroke-width="2"/>`;
  out += `<circle cx="${x + 76}" cy="${y + 8}" r="3" fill="${lampOn ? SODIUM : INK_EDGE}"/>`;
  for (let row = 0; row < rows; row += 1) {
    const ry = y + 16 + row * 14;
    if (row === lit) {
      out += `<rect x="${x + 8}" y="${ry}" width="68" height="8" rx="2" fill="${SODIUM}" opacity=".35"/>`;
      continue;
    }
    for (let dash = 0; dash < 5; dash += 1) {
      out += `<rect x="${x + 8 + dash * 14}" y="${ry + 2}" width="9" height="3" rx="1.5" fill="${DIM}" opacity=".6"/>`;
    }
  }
  return out;
}

function station(cx: number, cy: number, filled: boolean, dashed = false): string {
  return `<circle cx="${cx}" cy="${cy}" r="9" fill="${filled ? WHITE : INK}" stroke="${NEON}" stroke-width="4"${dashed ? ' stroke-dasharray="4 4" opacity=".6"' : ""}/>`;
}

function trainLight(x: number, y: number): string {
  return `<rect x="${x}" y="${y - 2}" width="26" height="4" rx="2" fill="${WHITE}"/><rect x="${x - 14}" y="${y - 2}" width="16" height="4" rx="2" fill="${NEON}" opacity=".5"/>`;
}

const MOTIFS: Readonly<Record<EmptyArtFamily, () => string>> = {
  // An empty platform under a departure board showing dashes.
  place: () =>
    `${board(58, 36, 3, true, null)}<rect x="40" y="136" width="120" height="8" rx="2" fill="${INK_EDGE}"/>` +
    `<rect x="40" y="150" width="120" height="3" fill="${NEON}" opacity=".5"/>`,
  // A departure board over a line, one train light approaching the station.
  start: () =>
    `${board(58, 34, 2, true, null)}<rect x="20" y="125" width="160" height="6" rx="3" fill="${NEON}" opacity=".5"/>` +
    `${station(140, 128, true)}${trainLight(52, 128)}`,
  // A lamp post with two long shadows.
  people: () =>
    `<rect x="97" y="52" width="6" height="96" rx="2" fill="${INK_EDGE}"/><circle cx="100" cy="50" r="10" fill="${SODIUM}" opacity=".85"/>` +
    `<path d="M100 150 L40 172 L52 176 Z" fill="${INK_EDGE}" opacity=".7"/><path d="M100 150 L160 172 L148 176 Z" fill="${INK_EDGE}" opacity=".7"/>` +
    `<rect x="30" y="148" width="140" height="4" rx="2" fill="${INK_EDGE}"/>`,
  // A quiet line, no trains.
  nothing: () =>
    `<rect x="20" y="98" width="160" height="4" fill="${NEON}" opacity=".35"/>${station(60, 100, false)}${station(140, 100, false)}`,
  // A departure board with one lit, blank row and a train light waiting at the platform.
  waiting: () =>
    `${board(58, 30, 3, true, 1)}<rect x="30" y="140" width="140" height="4" fill="${NEON}" opacity=".5"/>${trainLight(46, 142)}`,
  // One station, a line to an unbuilt station.
  devices: () =>
    `<rect x="60" y="98" width="80" height="4" fill="${NEON}" opacity=".5"/>${station(60, 100, true)}${station(140, 100, false, true)}`,
  // A departure board of dashes with its lamp dark.
  trouble: () => `${board(58, 50, 4, false, null)}`,
};

/** Kinds with a motif of their own (the chooser, no friends, the empty Canvas), else their family's. */
const KIND_MOTIFS: Partial<Readonly<Record<EmptyArtKind, () => string>>> = {
  // Two stations on one line, yours lit and one to reach, a train light between; a board with one lit row.
  "no-messages-dm": () =>
    `${board(58, 26, 2, true, 0)}<rect x="30" y="125" width="140" height="6" rx="3" fill="${NEON}" opacity=".5"/>` +
    `${station(56, 128, true)}${station(144, 128, false, true)}${trainLight(82, 128)}`,
  // A lamp over an empty platform and a station nobody rides to yet.
  "no-friends": () =>
    `${MOTIFS.people()}<rect x="118" y="126" width="54" height="6" rx="3" fill="${NEON}" opacity=".4"/>` +
    `${station(160, 129, false, true)}`,
  // A departure board with every row blank, above an empty platform.
  "blank-canvas": () =>
    `${board(58, 26, 4, true, null)}<rect x="36" y="130" width="128" height="8" rx="2" fill="${INK_EDGE}"/>` +
    `<rect x="36" y="144" width="128" height="3" fill="${NEON}" opacity=".5"/>`,
};

export function renderEmpty(kind: EmptyArtKind, _look: LookId, size: "inline" | "panel" | "page"): string {
  const px = EMPTY_ART_PX[size];
  const motif = KIND_MOTIFS[kind] ?? MOTIFS[EMPTY_ART_FAMILY[kind]];
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 200 200">${motif()}</svg>`;
}
