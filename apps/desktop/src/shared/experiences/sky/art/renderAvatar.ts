// Open Sky's avatar (design-system 11.7; the mockup's `.avatar__face`): a disc
// filled with the person's two-stop gradient (`radial-gradient(120% 120% at
// 26% 14%, a, b 58%)`), a faint inner rim and a soft base shade, and the
// initials in the person's initials colour at 0.36 of the size. An SVG loaded
// as an image cannot use the bundled Monda (11.1), so the initials are set in
// Segoe UI at the mockup's weight (700). Seeded by the account id: the colour
// is `people[fnv1a32(accountId) % n]` (11.3).

import type { LookId } from "../../../theme/experiences";
import { fnv1a32 } from "../../../ui/art/seed";
import { SKY_PEOPLE } from "../palettes";

function escapeText(text: string): string {
  return text.replace(/[&<>"]/g, (char) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[char] ?? char);
}

export function renderAvatar(seed: string, initials: string, _look: LookId, px: number): string {
  const person = SKY_PEOPLE[fnv1a32(seed) % SKY_PEOPLE.length];
  const size = Math.max(1, Math.round(px));
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 100 100">` +
    `<defs><radialGradient id="f" cx=".26" cy=".14" r="1.2"><stop offset="0" stop-color="${person.a}"/>` +
    `<stop offset=".58" stop-color="${person.b}"/></radialGradient>` +
    `<radialGradient id="s" cx=".5" cy=".5" r=".5"><stop offset=".8" stop-color="#000" stop-opacity="0"/>` +
    `<stop offset="1" stop-color="#000" stop-opacity=".1"/></radialGradient>` +
    `<clipPath id="c"><circle cx="50" cy="50" r="50"/></clipPath></defs>` +
    `<g clip-path="url(#c)"><rect width="100" height="100" fill="url(#f)"/>` +
    `<ellipse cx="50" cy="58" rx="56" ry="50" fill="url(#s)"/></g>` +
    `<circle cx="50" cy="50" r="49.5" fill="none" stroke="#fff" stroke-opacity=".2"/>` +
    `<text x="50" y="50" dy=".36em" text-anchor="middle" font-family="Segoe UI, sans-serif" font-weight="700" ` +
    `font-size="36" letter-spacing=".36" fill="${person.ink}">${escapeText(initials)}</text></svg>`
  );
}
