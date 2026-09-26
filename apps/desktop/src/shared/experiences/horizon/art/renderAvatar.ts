// Horizon's avatar (design-system 11.7; the mockup's `.av`): a disc filled
// with the person's gradient at 150 degrees, a soft highlight at its top-left
// (`radial-gradient(110% 110% at 30% 18%, rgb(255 255 255 / .34), transparent
// 46%)`), an 18 % white inner ring, and white initials at 0.36 of the size
// with a small shadow. An SVG loaded as an image can use system fonts only,
// so the initials are set in Segoe UI. Seeded by the account id: the colour
// is `people[fnv1a32(accountId) % n]` (11.3).

import type { LookId } from "../../../theme/experiences";
import { fnv1a32 } from "../../../ui/art/seed";
import { personPalette } from "../palettes";

function escapeText(text: string): string {
  const named: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" };
  return text.replace(/[&<>"]/g, (char) => named[char] ?? char);
}

export function renderAvatar(seed: string, initials: string, _look: LookId, px: number): string {
  const person = personPalette(fnv1a32(seed));
  const size = Math.max(1, Math.round(px));
  // One CSS px of the shadow's offset, in the 100-unit view.
  const unit = (100 / Math.max(16, size)).toFixed(2);
  const ring = (50 - Number(unit) / 2).toFixed(2);
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" ` +
    `viewBox="0 0 100 100"><defs>` +
    `<linearGradient id="g" x1=".158" y1="-.092" x2=".842" y2="1.092">` +
    `<stop offset="0" stop-color="${person.a}"/><stop offset="1" stop-color="${person.b}"/>` +
    `</linearGradient>` +
    `<radialGradient id="h" cx=".3" cy=".18" r="1.1">` +
    `<stop offset="0" stop-color="#fff" stop-opacity=".34"/>` +
    `<stop offset=".46" stop-color="#fff" stop-opacity="0"/></radialGradient>` +
    `<filter id="s" x="-20%" y="-20%" width="140%" height="140%">` +
    `<feDropShadow dx="0" dy="${unit}" stdDeviation="${unit}" flood-color="#000" ` +
    `flood-opacity=".35"/></filter></defs>` +
    `<circle cx="50" cy="50" r="50" fill="url(#g)"/>` +
    `<circle cx="50" cy="50" r="50" fill="url(#h)"/>` +
    `<circle cx="50" cy="50" r="${ring}" fill="none" stroke="#fff" stroke-opacity=".18" ` +
    `stroke-width="${unit}"/>` +
    `<text x="50" y="50" dy=".35em" text-anchor="middle" ` +
    `font-family="Segoe UI Variable Text, Segoe UI, sans-serif" font-weight="600" ` +
    `font-size="36" letter-spacing=".72" fill="${person.ink}" filter="url(#s)">` +
    `${escapeText(initials)}</text></svg>`
  );
}
