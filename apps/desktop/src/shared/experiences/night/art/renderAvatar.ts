// Night Transit avatars (design-system 11.7; the mockup's `.av`): a disc in
// the person's gradient (radial, lit from the top left), a 1 px inner
// hairline and a soft shade at the bottom, with the initials in condensed
// Bahnschrift 600 at 40 % of the size. Raw colours are allowed here (plan 6.6).

import type { LookId } from "../../../theme/experiences";
import { personOf } from "../palettes";

function escapeText(text: string): string {
  return text.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c] ?? c);
}

export function renderAvatar(seed: string, initials: string, _look: LookId, px: number): string {
  const person = personOf(seed);
  const hairline = (100 / Math.max(px, 1)).toFixed(3);
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 100 100">` +
    `<defs><radialGradient id="a" cx=".28" cy=".18" r="1.2" fx=".28" fy=".18">` +
    `<stop offset="0" stop-color="${person.b}"/><stop offset=".72" stop-color="${person.a}"/><stop offset="1" stop-color="${person.a}"/></radialGradient>` +
    `<linearGradient id="s" x1="0" y1="0" x2="0" y2="1"><stop offset=".6" stop-color="#000" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".18"/></linearGradient></defs>` +
    `<circle cx="50" cy="50" r="50" fill="url(#a)"/><circle cx="50" cy="50" r="50" fill="url(#s)"/>` +
    `<circle cx="50" cy="50" r="${(50 - Number(hairline) / 2).toFixed(3)}" fill="none" stroke="#fff" stroke-opacity=".14" stroke-width="${hairline}"/>` +
    `<text x="50" y="52" text-anchor="middle" dominant-baseline="central" font-family="Bahnschrift Condensed, Bahnschrift, Segoe UI, sans-serif" font-weight="600" font-size="40" letter-spacing=".8" fill="#fff" fill-opacity=".94">${escapeText(initials)}</text></svg>`
  );
}
