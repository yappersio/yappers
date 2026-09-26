// A small still iris for the accents (design-system 4.3 "Other
// transitions"): the metal ring, the graphite step and the nine blades at an
// aperture, drawn as one SVG in the barrel's units (the blades as the
// mockup's `irisPaths`: each the wedge beyond one side of the opening, cut
// by a far arc). The accents turn and scale it; they never redraw it. Raw
// colours are allowed in this module (plan 6.6).

import { A_OPEN, BLADES, RIN, irisRotation } from "./curves";

const f2 = (value: number) => value.toFixed(2);

/** The point where the ray from `o` along `d` meets the circle of radius `r` about the centre. */
function rayToCircle(o: [number, number], d: [number, number], r: number): [number, number] {
  const length = Math.hypot(d[0], d[1]);
  const ux = d[0] / length;
  const uy = d[1] / length;
  const b = o[0] * ux + o[1] * uy;
  const c = o[0] * o[0] + o[1] * o[1] - r * r;
  const t = -b + Math.sqrt(b * b - c);
  return [o[0] + ux * t, o[1] + uy * t];
}

/** The mockup's `irisPaths(a, rot)`: the blades, the alternate ones, and the opening's edge. */
export function irisPaths(a: number): { blades: string; alt: string; edge: string } {
  const r = a * RIN;
  const far = 1_150;
  const rot = irisRotation(a);
  const vertices: [number, number][] = [];
  for (let index = 0; index < BLADES; index += 1) {
    const angle = rot + (index * 2 * Math.PI) / BLADES;
    vertices.push([r * Math.cos(angle), r * Math.sin(angle)]);
  }
  let blades = "";
  let alt = "";
  for (let index = 0; index < BLADES; index += 1) {
    const A = vertices[index];
    const B = vertices[(index + 1) % BLADES];
    const C = vertices[(index + 2) % BLADES];
    const P = rayToCircle(B, [B[0] - A[0], B[1] - A[1]], far);
    const Q = rayToCircle(B, [C[0] - B[0], C[1] - B[1]], far);
    const d = `M${f2(B[0])} ${f2(B[1])}L${f2(P[0])} ${f2(P[1])}A${far} ${far} 0 0 1 ${f2(Q[0])} ${f2(Q[1])}Z`;
    blades += d;
    if (index % 2 === 0) alt += d;
  }
  const edge = `M${vertices.map(([x, y]) => `${f2(x)} ${f2(y)}`).join("L")}Z`;
  return { blades, alt, edge };
}

/** The still iris at aperture `a` (default: nearly closed) as an SVG element's markup. */
export function irisSvg(a = A_OPEN * 0.3): string {
  const { blades, alt, edge } = irisPaths(a);
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-500 -500 1000 1000" aria-hidden="true" focusable="false">` +
    `<defs><clipPath id="lens-accent-clip"><circle r="${RIN}"/></clipPath>` +
    `<radialGradient id="lens-accent-blade" cx="-180" cy="-250" r="780" gradientUnits="userSpaceOnUse">` +
    `<stop offset="0" stop-color="#4A4B52"/><stop offset=".45" stop-color="#25262B"/><stop offset="1" stop-color="#0D0E10"/></radialGradient></defs>` +
    `<circle r="478" fill="#C8C9C3"/><circle r="452" fill="#131417"/>` +
    `<g clip-path="url(#lens-accent-clip)"><path d="${blades}" fill="url(#lens-accent-blade)"/>` +
    `<path d="${alt}" fill="#fff" fill-opacity=".045"/>` +
    `<path d="${edge}" fill="none" stroke="rgba(255,255,255,.34)" stroke-width="6" stroke-linejoin="round"/></g>` +
    `<circle cy="-466" r="9" fill="#E2231A"/></svg>`
  );
}
