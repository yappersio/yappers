// Horizon's empty-state art (design-system 11.8, the "Horizon" column): one
// motif per family on a 100-unit square scaled to the size (inline 48, panel
// 96, page 200 px), always the globe's limb seen from the smoked glass: a
// bare arc with one dim beacon, two beacons on the arc, a star with an empty
// orbit, a calm horizon, a satellite passing over it, one beacon and an empty
// slot, a storm band on the horizon. No words: the empty state's title and
// description are DOM text (11.1). Raw colours are allowed in the art modules.

import type { EmptyArtKind } from "../../../theme/decorSlots";
import type { LookId } from "../../../theme/experiences";
import { EMPTY_ART_FAMILY, EMPTY_ART_PX } from "../../../ui/art/emptyArtKinds";

const SUN = "#fff2d6";
const ATMOS = "#8fd1ff";
const DIM = "#6f7f99";
const EMBER = "#ff9d6c";
const RELAY = "#ffc44d";
const VOICE = "#3ddc84";

/** The limb over the lower third: the earth shade, the air and the sun-coloured line. */
function limb(line = SUN): string {
  const arc = "M-6 64 A120 120 0 0 1 106 64";
  return (
    `<path d="${arc} L106 100 L-6 100 Z" fill="url(#earth)"/>` +
    `<path d="${arc}" fill="none" stroke="${ATMOS}" stroke-width="4" stroke-opacity=".22"/>` +
    `<path d="${arc}" fill="none" stroke="${line}" stroke-width="1" stroke-opacity=".92"/>`
  );
}

/** The arc's height at x (the limb's circle: centre (50, 172), radius 120). */
function arcY(x: number): number {
  return 172 - Math.sqrt(120 * 120 - (x - 50) * (x - 50));
}

function beacon(x: number, r: number, lit: boolean): string {
  const y = arcY(x).toFixed(1);
  const ring = lit ? ATMOS : DIM;
  const shine = `cx="${(x - r * 0.3).toFixed(1)}" cy="${(arcY(x) - r * 0.35).toFixed(1)}"`;
  return (
    (lit ? `<circle cx="${x}" cy="${y}" r="${r * 2.2}" fill="url(#halo)"/>` : "") +
    `<circle cx="${x}" cy="${y}" r="${r}" fill="${lit ? "#1b4a93" : "#18233a"}" ` +
    `stroke="${ring}" stroke-width="1.2"/>` +
    `<circle ${shine} r="${(r * 0.35).toFixed(1)}" fill="#fff" ` +
    `fill-opacity="${lit ? 0.35 : 0.12}"/>`
  );
}

function place(kind: EmptyArtKind): string {
  if (kind === "pick-space") {
    return limb() + beacon(34, 5, false) + beacon(50, 8, true) + beacon(66, 5, false);
  }
  return limb() + beacon(50, 7, false);
}

function start(kind: EmptyArtKind): string {
  const link =
    `<path d="M38 ${arcY(38).toFixed(1)} Q50 44 62 ${arcY(62).toFixed(1)}" fill="none" ` +
    `stroke="${ATMOS}" stroke-width="1" stroke-dasharray="2 3"/>`;
  if (kind === "voice-empty") {
    const live = `<circle cx="38" cy="${(arcY(38) + 9).toFixed(1)}" r="1.6" fill="${VOICE}"/>`;
    return limb() + beacon(38, 6, true) + beacon(62, 6, false) + link + live;
  }
  return limb() + beacon(38, 6, true) + beacon(62, 6, true) + link;
}

function people(kind: EmptyArtKind): string {
  const star =
    `<path d="M50 34 l2.4 5.6 6 .6 -4.6 4 1.4 5.8 -5.2 -3 -5.2 3 1.4 -5.8 -4.6 -4 6 -.6 Z" ` +
    `fill="${SUN}"/>`;
  const orbit =
    `<ellipse cx="50" cy="42" rx="24" ry="9" fill="none" stroke="${ATMOS}" stroke-width="1" ` +
    `stroke-dasharray="1.5 4" stroke-linecap="round"/>`;
  const mark =
    kind === "no-blocked" ? `<path d="M36 54 L64 30" stroke="${EMBER}" stroke-width="1.6"/>` : "";
  return limb() + orbit + star + mark;
}

function nothing(kind: EmptyArtKind): string {
  const sun =
    `<circle cx="50" cy="${(arcY(50) - 1).toFixed(1)}" r="7" fill="url(#halo)"/>` +
    `<circle cx="50" cy="${arcY(50).toFixed(1)}" r="2.6" fill="${SUN}"/>`;
  const done =
    kind === "nothing-needs-you"
      ? `<path d="M42 38 l5 5 11 -11" fill="none" stroke="${ATMOS}" stroke-width="2"/>`
      : "";
  return limb() + sun + done;
}

function waiting(): string {
  return (
    limb() +
    `<path d="M14 40 Q50 18 86 40" fill="none" stroke="${ATMOS}" stroke-width=".8" ` +
    `stroke-dasharray="1 3" stroke-opacity=".7"/>` +
    `<g transform="translate(60 25) rotate(20)">` +
    `<rect x="-3" y="-2" width="6" height="4" fill="${SUN}"/>` +
    `<rect x="-11" y="-1.2" width="6" height="2.4" fill="${ATMOS}"/>` +
    `<rect x="5" y="-1.2" width="6" height="2.4" fill="${ATMOS}"/></g>`
  );
}

function devices(): string {
  const y = arcY(62);
  return (
    limb() +
    beacon(38, 6, true) +
    `<circle cx="62" cy="${y.toFixed(1)}" r="6" fill="none" stroke="${DIM}" stroke-width="1.2" ` +
    `stroke-dasharray="2 2"/>`
  );
}

function trouble(kind: EmptyArtKind): string {
  let storm = "";
  for (let index = 0; index < 5; index += 1) {
    const x = 22 + index * 14;
    storm +=
      `<path d="M${x} ${38 + (index % 2) * 3} l-4 12" stroke="${ATMOS}" stroke-width="1" ` +
      `stroke-opacity=".6"/>`;
  }
  const band =
    `<ellipse cx="50" cy="36" rx="40" ry="9" fill="#2a3450"/>` +
    `<ellipse cx="44" cy="32" rx="22" ry="7" fill="#35405e"/>`;
  const bolt =
    kind === "error"
      ? `<path d="M52 40 l-5 9 h5 l-4 8" fill="none" stroke="${RELAY}" stroke-width="1.6"/>`
      : "";
  return limb(kind === "offline" ? DIM : SUN) + band + storm + bolt;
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

const DEFS =
  `<defs><linearGradient id="earth" x1="0" y1="64" x2="0" y2="100" ` +
  `gradientUnits="userSpaceOnUse">` +
  `<stop offset="0" stop-color="#1b4a93" stop-opacity=".55"/>` +
  `<stop offset="1" stop-color="#0a1834" stop-opacity="0"/></linearGradient>` +
  `<radialGradient id="halo"><stop offset="0" stop-color="${SUN}" stop-opacity=".55"/>` +
  `<stop offset=".5" stop-color="${ATMOS}" stop-opacity=".2"/>` +
  `<stop offset="1" stop-color="${ATMOS}" stop-opacity="0"/></radialGradient></defs>`;

export function renderEmpty(
  kind: EmptyArtKind,
  _look: LookId,
  size: "inline" | "panel" | "page",
): string {
  const px = EMPTY_ART_PX[size];
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 100 100">` +
    `${DEFS}${motif(kind)}</svg>`
  );
}
