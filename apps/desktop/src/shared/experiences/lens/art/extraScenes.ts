import { LENS_PERSON_SKIES } from "../palettes";
import type { PersonScene } from "./scenes";

function scene(key: string, sky: number, body: string): PersonScene {
  const [top, bottom] = LENS_PERSON_SKIES[sky];
  return { key, body:
    `<linearGradient id="${key}" x1="0" y1="0" x2="0" y2="1">` +
    `<stop offset="0" stop-color="${top}"/><stop offset="1" stop-color="${bottom}"/>` +
    `</linearGradient><rect width="64" height="64" fill="url(#${key})"/>${body}` };
}

// Original 64-unit windows: broad silhouettes, one focal detail, the existing fourteen skies.
export const EXTRA_PERSON_SCENES: readonly PersonScene[] = [
  scene("tidal-pools", 0,
    `<circle cx="48" cy="16" r="6" fill="#FFF2CC"/>` +
    `<path d="M0 39Q18 30 32 40T64 39V64H0Z" fill="#D9A77B"/>` +
    `<path d="M0 48Q10 36 24 45T50 44L64 51V64H0Z" fill="#3A8DB0"/>` +
    `<ellipse cx="31" cy="53" rx="13" ry="5" fill="#1A5582"/>` +
    `<path d="M23 51h12M47 58h10" stroke="#D8E8FB" stroke-linecap="round"/>`),
  scene("ridge-tram", 1,
    `<circle cx="16" cy="24" r="7" fill="#FFE3BD"/>` +
    `<path d="M0 50L16 36 27 44 46 30 64 42V64H0Z" fill="#3C3673"/>` +
    `<path d="M0 30L64 12M34 21v8" stroke="#6D7A8D" stroke-width="2"/>` +
    `<rect x="25" y="29" width="18" height="14" rx="3" fill="#E4472F"/>` +
    `<path d="M28 32h5v5h-5ZM35 32h5v5h-5Z" fill="#FFEDE4"/>`),
  scene("stone-arch", 2,
    `<ellipse cx="16" cy="17" rx="12" ry="4" fill="#FFF6E2"/>` +
    `<rect y="49" width="64" height="15" fill="#3A6DAF"/>` +
    `<path d="M8 50V31Q32 7 56 31V50H44V34Q32 22 20 34V50Z" fill="#D9A77B"/>` +
    `<path d="M12 30L17 34M25 22L27 29M39 22L37 29M52 30L47 34" ` +
    `stroke="#C85A3B" stroke-width="2"/><path d="M24 55h16" stroke="#CFE2FA"/>`),
  scene("cedar-lake", 3,
    `<path d="M0 42Q18 27 36 38T64 33V64H0Z" fill="#79B892"/>` +
    `<rect y="47" width="64" height="17" fill="#3A8DB0"/>` +
    `<path d="M15 17L4 38H10L2 47H28L20 38H26Z" fill="#3D8B64"/>` +
    `<path d="M15 35v15" stroke="#3F5A48" stroke-width="2"/>` +
    `<path d="M36 53h18M40 58h10" stroke="#F1FAF4" stroke-opacity=".6"/>`),
  scene("glasshouse", 4,
    `<circle cx="48" cy="16" r="6" fill="#FFF7DC"/>` +
    `<rect y="49" width="64" height="15" fill="#79B892"/>` +
    `<path d="M10 49V31L32 15 54 31V49Z" fill="#DCE6F3"/>` +
    `<path d="M10 31H54M20 24V49M32 16V49M44 24V49M10 40H54" ` +
    `stroke="#56677F" stroke-width="1.6"/>` +
    `<path d="M16 47L21 36 26 47ZM35 47L40 32 46 47Z" fill="#3D8B64"/>`),
  scene("waterfall", 5,
    `<path d="M0 26L23 20 26 49H0ZM38 20L64 27V56H36Z" fill="#5775AD"/>` +
    `<path d="M24 21H39L36 51Q32 58 27 51Z" fill="#DDEBFB"/>` +
    `<path d="M29 24L30 47M35 27L33 49" stroke="#6FA5EC" stroke-width="2"/>` +
    `<ellipse cx="32" cy="55" rx="26" ry="7" fill="#3A6DAF"/>` +
    `<ellipse cx="32" cy="53" rx="12" ry="3" fill="#DDEBFB"/>`),
  scene("sail-cove", 6,
    `<circle cx="45" cy="26" r="8" fill="#FFF1D8"/>` +
    `<rect y="40" width="64" height="24" fill="#7E8FC2"/>` +
    `<path d="M0 31L14 37 18 50 9 64H0ZM64 32L52 38 48 51 57 64H64Z" fill="#B84E35"/>` +
    `<path d="M27 49V29L39 46H29" fill="#FFF7E8"/>` +
    `<path d="M22 50H41L37 54H26Z" fill="#352B63"/>`),
  scene("vineyard", 7,
    `<circle cx="48" cy="18" r="6" fill="#FFF7E6"/>` +
    `<path d="M0 44Q20 26 40 39T64 37V64H0Z" fill="#79B892"/>` +
    `<path d="M0 55L64 43M0 64L64 50M22 64L64 57" stroke="#3D8B64" stroke-width="3"/>` +
    `<path d="M12 36V25H24V36Z" fill="#FBEBD0"/>` +
    `<path d="M9 26L18 18 27 26Z" fill="#C8603F"/>`),
  scene("salt-dunes", 8,
    `<circle cx="19" cy="23" r="8" fill="#FFF7E6"/>` +
    `<path d="M0 48Q16 27 39 38T64 35V64H0Z" fill="#D9A77B"/>` +
    `<path d="M0 59Q32 33 64 49V64H0Z" fill="#FBEBD0"/>` +
    `<path d="M7 58Q33 38 57 50" fill="none" stroke="#C4773F" stroke-width="1.5"/>` +
    `<path d="M38 31l4-2 4 2M47 23l3-2 3 2" fill="none" stroke="#4E6C8C"/>`),
  scene("meteor-lake", 9,
    `<path d="M16 11L38 24" stroke="#E8F1F8" stroke-width="2"/>` +
    `<circle cx="38" cy="24" r="2.5" fill="#FFF7DC"/>` +
    `<circle cx="49" cy="12" r="1" fill="#fff"/><circle cx="10" cy="29" r="1" fill="#fff"/>` +
    `<path d="M0 46L15 30 29 43 44 34 64 47V64H0Z" fill="#0A1A2B"/>` +
    `<path d="M16 64L28 47H38L52 64Z" fill="#23577A"/>` +
    `<path d="M28 54h10M25 59h16" stroke="#6DF0B8" stroke-opacity=".6"/>`),
  scene("hill-fort", 10,
    `<circle cx="17" cy="28" r="8" fill="#FFF3DE"/>` +
    `<path d="M0 62Q32 29 64 59V64H0Z" fill="#6A5CAE"/>` +
    `<path d="M22 44V28H27V32H32V28H37V32H42V28H47V48Z" fill="#E2B888"/>` +
    `<path d="M32 46V38Q36 34 40 38V47Z" fill="#463B86"/>` +
    `<path d="M30 55Q37 48 36 44" fill="none" stroke="#FFD9B8" stroke-width="3"/>`),
  scene("desert-oasis", 11,
    `<circle cx="45" cy="22" r="8" fill="#FFF7DC"/>` +
    `<path d="M0 44Q18 34 34 42T64 39V64H0Z" fill="#D9A874"/>` +
    `<ellipse cx="30" cy="53" rx="20" ry="7" fill="#3A8DB0"/>` +
    `<path d="M17 51Q20 36 16 27M44 49Q41 39 45 31" fill="none" ` +
    `stroke="#7A4A2A" stroke-width="2.5"/>` +
    `<path d="M4 29Q16 16 28 29L16 26ZM33 33Q44 22 56 34L45 30Z" fill="#3E6A4B"/>`),
  scene("cloud-bridge", 12,
    `<ellipse cx="12" cy="45" rx="20" ry="10" fill="#E6F2FC"/>` +
    `<ellipse cx="57" cy="49" rx="22" ry="12" fill="#FFF6E2"/>` +
    `<path d="M8 37H56M16 37V20M48 37V20M4 27Q32 43 60 27M24 35V37M40 35V37" ` +
    `fill="none" stroke="#E2503A" stroke-width="2"/>` +
    `<path d="M8 40H56" stroke="#7A4A2A" stroke-width="3"/>`),
  scene("sunflower-field", 13,
    `<path d="M0 43Q22 33 45 42T64 39V64H0Z" fill="#6FAE6A"/>` +
    `<path d="M14 60V37M33 64V33M51 60V40" stroke="#3F7D3F" stroke-width="2"/>` +
    `<g fill="#F2B640"><circle cx="14" cy="36" r="6"/><circle cx="33" cy="32" r="7"/>` +
    `<circle cx="51" cy="39" r="5"/></g><g fill="#7A4A2A"><circle cx="14" cy="36" r="2.5"/>` +
    `<circle cx="33" cy="32" r="3"/><circle cx="51" cy="39" r="2"/></g>`),
];
