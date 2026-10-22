// Aperture's scenes (design-system 4.3, 11.6, 11.7; the mockup's `SCENES`,
// `PLACES` and `frame()`).
//
//   - Person scenes: every avatar is a tiny portal onto a place of its own.
//     The mockup's fourteen 64 x 64 scenes are carried over verbatim; a
//     person's scene is `fnv1a32(accountId) % 14` (renderAvatar.ts), the
//     same rule that picks their colours (palettes.ts).
//   - Framings: how a Space's artwork is framed in the switcher's lens, the
//     header window and the portal's full-window camera (`PlaceFramings`).
//
// Raw colours are allowed in this module (plan 6.6).

export interface PersonScene {
  key: string;
  /** The scene's SVG content in its 64 x 64 space. */
  body: string;
}

/** The mockup's person scenes (`SCENES`, line 709), in its order. */
export const PERSON_SCENES: readonly PersonScene[] = [
  {
    key: "deniz",
    body:
      `<linearGradient id="gdz1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#5F9BEA"/><stop offset="1" stop-color="#D8E8FB"/></linearGradient><linearGradient id="gdz2" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#2F8DB7"/><stop offset="1" stop-color="#1A5582"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gdz1)"/><circle cx="46" cy="18" r="6.5" fill="#FFF2CC"/><ellipse cx="17" cy="22" rx="10" ry="3.4" fill="#FFF7E8" opacity=".9"/>` +
      `<path d="M0 39c7-3 13-3 20-1.5s12-2 19-1.5 14 2 25 0V44H0z" fill="#8EA8CC"/><path d="M8 39.5v-6M40 38v-6.5" stroke="#6F8AB3" stroke-width="1.2"/>` +
      `<rect y="43" width="64" height="21" fill="url(#gdz2)"/><path d="M4 50h9M44 57h12M26 61h8" stroke="#fff" stroke-opacity=".35" stroke-width="1" stroke-linecap="round"/>` +
      `<path d="M21 51.5h19l-2.6 3.4H23.6z" fill="#FDFDFD"/><rect x="25" y="47.8" width="10" height="3.7" rx=".6" fill="#FDFDFD"/><rect x="29" y="45.3" width="2" height="2.6" fill="#E0442E"/>`,
  },
  {
    key: "mei",
    body:
      `<linearGradient id="gme1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#5E62B9"/><stop offset=".55" stop-color="#D98BB0"/><stop offset="1" stop-color="#FFC592"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gme1)"/><circle cx="18" cy="43" r="8" fill="#FFE3BD"/>` +
      `<path d="M45 13 49.8 50h-9.6z" fill="#E4472F"/><path d="M42.5 31h5l.45 2.8h-5.9zM41.4 41.5h7.2l.4 2.6h-8z" fill="#FFEDE4"/><path d="M45 7.5v6" stroke="#E4472F" stroke-width="1.3"/>` +
      `<path d="M0 47h5v-5h4v7h4v-10h5v8h3v-4h5v6h3v-8h5v5h4v-3h5v6h4v-4h5v5h3V64H0z" fill="#3C3673"/>`,
  },
  {
    key: "emre",
    body:
      `<linearGradient id="gem1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#4E8BDD"/><stop offset="1" stop-color="#CFE2FA"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gem1)"/><ellipse cx="13" cy="18" rx="11" ry="5" fill="#FFF6E2"/><ellipse cx="21" cy="14.5" rx="7" ry="5" fill="#FFF6E2"/><ellipse cx="53" cy="25" rx="9" ry="3.5" fill="#FFF6E2" opacity=".85"/>` +
      `<path d="M0 50l7-4 7 3 6-4 5 3V64H0zM40 48l6-3 6 3 6-4 6 3V64H40z" fill="#DCE6F3"/>` +
      `<rect x="27" y="27" width="10" height="30" fill="#C85A3B"/><rect x="26" y="25.5" width="12" height="3" fill="#EBD9C5"/><path d="M25.6 26 32 10.5 38.4 26z" fill="#6D7A8D"/>` +
      `<path d="M29 33h1.6v3H29zM33.4 33H35v3h-1.6zM29 40h1.6v3H29zM33.4 40H35v3h-1.6z" fill="#7A3322"/>` +
      `<path d="M0 56l6-3 5 2 6-3 6 3 5-2 7 3 6-3 5 2 6-3 6 3 6-2V64H0z" fill="#D06A48"/>`,
  },
  {
    key: "aiko",
    body:
      `<linearGradient id="gai1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#8FD0B4"/><stop offset="1" stop-color="#F1FAF4"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gai1)"/><circle cx="45" cy="20" r="7" fill="#FFF7DC"/>` +
      `<path d="M0 40c10-8 20-8 30-3s22 3 34-4V64H0z" fill="#79B892"/><path d="M0 50c12-6 24-5 36 0s20 2 28-2V64H0z" fill="#3D8B64"/>` +
      `<path d="M16 35.5q9 1.2 18 0M18 39h14M20.5 36v13M29.5 36v13" stroke="#D6402B" stroke-width="2.2" stroke-linecap="round" fill="none"/>`,
  },
  {
    key: "jonas",
    body:
      `<linearGradient id="gjo1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#8FA9CF"/><stop offset="1" stop-color="#E7ECF4"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gjo1)"/><ellipse cx="48" cy="16" rx="9" ry="3.2" fill="#fff" opacity=".75"/>` +
      `<path d="M32 7v45" stroke="#3B4A61" stroke-width="2.4"/><circle cx="32" cy="27" r="5.2" fill="#3B4A61"/><path d="M29.2 26h5.6" stroke="#9FB2CF" stroke-width="1"/>` +
      `<path d="M0 52h7v-7h6v7h5v-10h8v10h12v-6h7v6h6v-8h7v8h6V64H0z" fill="#56677F"/>`,
  },
  {
    key: "kenji",
    body:
      `<linearGradient id="gke1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#6FA5EC"/><stop offset="1" stop-color="#DDEBFB"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gke1)"/><path d="M2 50 25 24q7-6 14 0l23 26z" fill="#5775AD"/>` +
      `<path d="M21 28.6 25 24q7-6 14 0l4 4.6-4.2 2.2-3.4-3-3.4 3.2-3.4-3.2-3.4 3z" fill="#fff"/><rect y="50" width="64" height="14" fill="#3A6DAF"/>` +
      `<path d="M8 55h14M36 58h18" stroke="#fff" stroke-opacity=".4" stroke-linecap="round"/>`,
  },
  {
    key: "sofia",
    body:
      `<linearGradient id="gso1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#EE8B70"/><stop offset=".6" stop-color="#F7B98A"/><stop offset="1" stop-color="#FBD9A6"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gso1)"/><circle cx="40" cy="36" r="9" fill="#FFF1D8"/><rect y="45" width="64" height="19" fill="#7E8FC2"/>` +
      `<path d="M30 49h28M36 53h16" stroke="#FFE3C8" stroke-opacity=".6" stroke-linecap="round"/>` +
      `<path d="M0 50l5-4 5 3 5-5 6 4 4-3 5 4V64H0z" fill="#B84E35"/><path d="M44 53l6-3 5 2 5-3 4 2V64H44z" fill="#C8603F"/>`,
  },
  {
    key: "lucas",
    body:
      `<linearGradient id="glu1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#B9AEEA"/><stop offset="1" stop-color="#F1EEFC"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#glu1)"/><circle cx="20" cy="22" r="6" fill="#FFF7E6"/><rect y="40" width="64" height="24" fill="#9C88D6"/>` +
      `<path d="M32 40 0 50M32 40 0 62M32 40 14 64M32 40 32 64M32 40 50 64M32 40 64 62M32 40 64 50" stroke="#7B66BE" stroke-width="2.4"/>` +
      `<circle cx="50" cy="34" r="5" fill="#3F5A48"/><path d="M50 37v4" stroke="#3F5A48" stroke-width="1.4"/>`,
  },
  {
    key: "ana",
    body:
      `<linearGradient id="gan1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#FFA99A"/><stop offset="1" stop-color="#FFE5DA"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gan1)"/><path d="M26 48c2-14 6-22 10-22s6 10 8 22z" fill="#4E6C8C"/><path d="M4 48c3-6 7-9 11-9s6 4 8 9z" fill="#6B86A3"/>` +
      `<rect y="48" width="64" height="16" fill="#3A8DB0"/><path d="M8 54h10M40 57h14" stroke="#fff" stroke-opacity=".4" stroke-linecap="round"/>`,
  },
  {
    key: "ingrid",
    body:
      `<linearGradient id="gin1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#0E2340"/><stop offset="1" stop-color="#23577A"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gin1)"/><path d="M-4 30C10 18 22 26 34 16s22-6 34-12v10C56 20 46 18 34 28S10 30-4 40z" fill="#6DF0B8" opacity=".5"/>` +
      `<circle cx="12" cy="10" r=".9" fill="#fff"/><circle cx="50" cy="30" r=".8" fill="#fff"/><circle cx="26" cy="7" r=".7" fill="#fff"/>` +
      `<path d="M0 50 14 36l8 7 10-12 12 13 8-6 12 12V64H0z" fill="#0A1A2B"/><path d="M10.5 39.5 14 36l3 2.6M28.5 35l3.5-4 4 4.3" stroke="#E8F1F8" stroke-width="1.3" fill="none"/>`,
  },
  {
    key: "selin",
    body:
      `<linearGradient id="gse1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#FF8E70"/><stop offset=".55" stop-color="#FFB98C"/><stop offset="1" stop-color="#FFDDB0"/></linearGradient><linearGradient id="gse2" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#6A5CAE"/><stop offset="1" stop-color="#463B86"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gse1)"/><circle cx="20" cy="38" r="8" fill="#FFF3DE"/><rect y="44" width="64" height="20" fill="url(#gse2)"/>` +
      `<path d="M12 48h16M16 52h9" stroke="#FFD9B8" stroke-opacity=".7" stroke-linecap="round"/><path d="M40 48h14v-2H40zM43 46v-8l2-2v-3l1.5-2 1.5 2v3l2 2v8z" fill="#352B63"/>`,
  },
  {
    key: "marco",
    body:
      `<linearGradient id="gma1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#F0CD94"/><stop offset="1" stop-color="#FBEBD0"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gma1)"/><path d="M20 44c0-9 5.4-15 12-15s12 6 12 15z" fill="#C4773F"/><rect x="30.5" y="23.5" width="3" height="6" fill="#C4773F"/>` +
      `<path d="M16 44h32v4H16z" fill="#E2B888"/><path d="M0 48h64v16H0z" fill="#D9A874"/><ellipse cx="10" cy="42" rx="2.6" ry="8" fill="#3E6A4B"/><ellipse cx="54" cy="41" rx="2.6" ry="9" fill="#3E6A4B"/>`,
  },
  {
    key: "can",
    body:
      `<linearGradient id="gca1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#86BFF3"/><stop offset="1" stop-color="#E6F2FC"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gca1)"/><circle cx="24" cy="21" r="8.5" fill="#E2503A"/><path d="M20.6 28.5 22.6 33h2.8l2-4.5z" fill="#E2503A"/><rect x="22.6" y="33.5" width="2.8" height="2.6" fill="#7A4A2A"/>` +
      `<circle cx="46" cy="29" r="5.2" fill="#F2B640"/><rect x="45" y="35.6" width="2" height="1.9" fill="#7A4A2A"/>` +
      `<path d="M0 50c4-6 8-10 12-4 3-7 7-9 10-2 4-5 9-6 12 1 4-4 9-5 14 0 5-4 10-3 16 1V64H0z" fill="#D9A77B"/>`,
  },
  {
    key: "elif",
    body:
      `<linearGradient id="gel1" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#A9D5F5"/><stop offset="1" stop-color="#F1F8FE"/></linearGradient>` +
      `<rect width="64" height="64" fill="url(#gel1)"/><rect y="46" width="64" height="18" fill="#6FAE6A"/><path d="M16 60V43M30 62V39M45 60V43" stroke="#3F7D3F" stroke-width="2"/>` +
      `<path d="M12.3 43c0-4.4 1.6-6.6 3.7-6.6s3.7 2.2 3.7 6.6q-3.7 2-7.4 0zM26.3 39c0-4.6 1.6-7 3.7-7s3.7 2.4 3.7 7q-3.7 2-7.4 0zM41.3 43c0-4.4 1.6-6.6 3.7-6.6s3.7 2.2 3.7 6.6q-3.7 2-7.4 0z" fill="#E2463A"/>`,
  },
];

// ---------------------------------------------------------------------------
// Place framings (the mockup's `PLACES` and `frame()`).

/** A picture framed in a box: its width `W` (CSS px) with the normalised point `f` at the box's centre. */
export interface Framing {
  W: number;
  f: readonly [number, number];
}

export interface PlaceFramings {
  /** The switcher's lens: the image is `k` times the glass wide. */
  lens: { k: number; f: readonly [number, number] };
  /** The header window (a 200 px wide image box, the 176 px window 12 px inside it). */
  win: Framing;
  /** The portal's full-window camera at 1440 x 900. */
  portal: Framing;
}

/** New catalog images are centered; no retired-image focal points are reused. */
export const CATALOG_FRAMINGS:PlaceFramings={lens:{k:1.8,f:[.5,.5]},win:{W:200,f:[.5,.5]},portal:{W:1440,f:[.5,.5]}};

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));

/** Where a picture of `aspect` (width / height) sits in a `bw` x `bh` box (the mockup's `frame()`). */
export function frameBox(
  aspect: number,
  bw: number,
  bh: number,
  width: number,
  f: readonly [number, number],
): { W: number; H: number; x: number; y: number } {
  const W = Math.max(width, bw, bh * aspect);
  const H = W / aspect;
  return { W, H, x: clamp(bw / 2 - f[0] * W, bw - W, 0), y: clamp(bh / 2 - f[1] * H, bh - H, 0) };
}
