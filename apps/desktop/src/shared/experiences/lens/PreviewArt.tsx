// Aperture's picker miniature (design-system 11.9, 4.3): the mockup's shell
// at one sixth of 1440 x 900 -- the title band with the aperture mark and
// the centred search, the sidebar on the frame colour with the lens row
// (the current lens larger, the red index dot under it), the Space's name,
// channel rows (one raised) and the identity; the white sheet with the pill
// window in the channel header, two message groups with lens avatars, the
// floating composer, and the members column beside a hairline. Coloured by
// the look's tokens through `style` fills, so it always matches the card's
// look; 64 nodes.

import type { CSSProperties } from "react";

import type { LookId } from "../../theme/experiences";

function fill(token: string, opacity?: number): CSSProperties {
  return opacity === undefined ? { fill: `var(${token})` } : { fill: `var(${token})`, fillOpacity: opacity };
}

function ring(token: string, width: number): CSSProperties {
  return { fill: "none", stroke: `var(${token})`, strokeWidth: width };
}

/** A lens: a metal ring (secondary line) around graphite glass (primary text) with a sky picture. */
function Lens({ cx, cy, r, picture }: { cx: number; cy: number; r: number; picture: string }) {
  return (
    <>
      <circle cx={cx} cy={cy} r={r} style={fill("--hub-text-disabled")} />
      <circle cx={cx} cy={cy} r={r - 0.5} style={fill(picture)} />
    </>
  );
}

export function PreviewArt({ look }: { look: "lens-light" | "lens-dark" | LookId }) {
  return (
    <svg
      aria-hidden="true"
      data-scope="preview-art"
      data-part="root"
      data-look={look}
      focusable="false"
      viewBox="0 0 240 150"
      preserveAspectRatio="xMidYMid slice"
      className="hub-has-scope hub-scope-preview-art hub-has-part hub-part-root"
    >
      <rect x="0" y="0" width="240" height="150" style={fill("--hub-bg-window")} />

      {/* title band: mark, destinations, search, status, caption buttons */}
      <circle cx="5.2" cy="3.7" r="2.2" style={fill("--hub-text-disabled")} />
      <circle cx="5.2" cy="3.7" r="1.7" style={fill("--hub-text-primary")} />
      <rect x="10" y="3" width="2.4" height="1.6" rx="0.4" style={fill("--hub-text-secondary")} />
      <rect x="16" y="3" width="2.4" height="1.6" rx="0.4" style={fill("--hub-text-secondary")} />
      <rect x="22" y="3" width="2.4" height="1.6" rx="0.4" style={fill("--hub-text-secondary")} />
      <circle cx="18.8" cy="2.4" r="0.8" style={fill("--hub-attention")} />
      <rect x="85" y="1.3" width="70" height="5" rx="1.5" style={fill("--hub-surface-raised", 0.7)} />
      <rect x="88" y="3.3" width="18" height="1" rx="0.5" style={fill("--hub-text-tertiary")} />
      <circle cx="197" cy="3.7" r="0.6" style={fill("--hub-positive")} />
      <rect x="199" y="3.2" width="9" height="1" rx="0.5" style={fill("--hub-text-tertiary")} />
      <rect x="219" y="3.4" width="2" height="0.5" style={fill("--hub-text-secondary")} />
      <rect x="226" y="2.8" width="1.8" height="1.8" rx="0.3" style={ring("--hub-text-secondary", 0.4)} />
      <rect x="233" y="3.4" width="2" height="0.5" style={fill("--hub-text-secondary")} />

      {/* lens row: the current lens, four others, the add lens */}
      <Lens cx={6.2} cy={12.8} r={3.5} picture="--hub-accent" />
      <circle cx="6.2" cy="17.3" r="0.4" style={fill("--hub-attention")} />
      <Lens cx={14} cy={12.8} r={2.8} picture="--hub-attention" />
      <Lens cx={21.3} cy={12.8} r={2.8} picture="--hub-accent-pressed" />
      <Lens cx={28.6} cy={12.8} r={2.8} picture="--hub-text-primary" />
      <Lens cx={35.9} cy={12.8} r={2.8} picture="--hub-warning" />
      <circle cx="42.8" cy="12.8" r="2.5" style={ring("--hub-line-strong", 0.3)} />
      <circle cx="16.3" cy="10.5" r="1" style={fill("--hub-attention")} />

      {/* Space name and channels */}
      <rect x="3.3" y="21" width="17" height="3" rx="0.8" style={fill("--hub-text-primary")} />
      <rect x="3.3" y="26" width="14" height="1.2" rx="0.6" style={fill("--hub-text-tertiary")} />
      <rect x="3.6" y="31.5" width="10" height="1" rx="0.5" style={fill("--hub-text-tertiary")} />
      <rect x="5" y="35.4" width="20" height="1.5" rx="0.75" style={fill("--hub-text-secondary")} />
      <rect x="1.7" y="40.2" width="43" height="5.3" rx="1.5" style={fill("--hub-surface-raised")} />
      <rect x="5" y="42" width="18" height="1.6" rx="0.8" style={fill("--hub-text-primary")} />
      <rect x="5" y="49" width="16" height="1.5" rx="0.75" style={fill("--hub-text-secondary")} />
      <circle cx="42" cy="49.7" r="1.4" style={fill("--hub-text-primary")} />
      <rect x="5" y="54.5" width="22" height="1.5" rx="0.75" style={fill("--hub-text-secondary")} />
      <rect x="3.6" y="61" width="10" height="1" rx="0.5" style={fill("--hub-text-tertiary")} />
      <rect x="5" y="65" width="14" height="1.5" rx="0.75" style={fill("--hub-text-secondary")} />
      <circle cx="42" cy="65.7" r="1.4" style={fill("--hub-attention")} />
      <Lens cx={5.6} cy={143} r={2.8} picture="--hub-accent" />
      <rect x="10.5" y="141.6" width="14" height="1.6" rx="0.8" style={fill("--hub-text-primary")} />
      <rect x="10.5" y="144.4" width="10" height="1.1" rx="0.55" style={fill("--hub-text-tertiary")} />

      {/* the sheet: header window, messages, composer, members */}
      <rect x="46.7" y="7.3" width="192" height="141.4" rx="2.3" style={fill("--hub-surface-reading-solid")} />
      <rect x="46.7" y="7.3" width="192" height="141.4" rx="2.3" style={ring("--hub-line-subtle", 0.3)} />
      <rect x="50" y="9" width="29.3" height="8" rx="4" style={fill("--hub-accent")} />
      <rect x="50" y="13" width="29.3" height="4" rx="2" style={fill("--hub-accent-pressed")} />
      <rect x="82.5" y="10.3" width="20" height="2.2" rx="0.8" style={fill("--hub-text-primary")} />
      <rect x="82.5" y="14" width="40" height="1.2" rx="0.6" style={fill("--hub-text-tertiary")} />
      <rect x="46.7" y="18.6" width="148.6" height="0.3" style={fill("--hub-line-subtle")} />
      <Lens cx={53.7} cy={84} r={3} picture="--hub-positive" />
      <rect x="59" y="82" width="16" height="1.8" rx="0.8" style={fill("--hub-text-primary")} />
      <rect x="59" y="85.5" width="90" height="1.6" rx="0.8" style={fill("--hub-text-body")} />
      <rect x="59" y="88.5" width="60" height="1.6" rx="0.8" style={fill("--hub-text-body")} />
      <rect x="59" y="92" width="60" height="34" rx="2" style={fill("--hub-accent-soft")} />
      <Lens cx={53.7} cy={113} r={3} picture="--hub-accent" />
      <rect x="59" y="111" width="14" height="1.8" rx="0.8" style={fill("--hub-text-primary")} />
      <rect x="59" y="114.5" width="80" height="1.6" rx="0.8" style={fill("--hub-text-body")} />
      <rect x="50" y="136.7" width="142" height="9.3" rx="2.6" style={fill("--hub-surface-raised")} />
      <rect x="50" y="136.7" width="142" height="9.3" rx="2.6" style={ring("--hub-line-default", 0.3)} />
      <circle cx="186.7" cy="141.3" r="3.2" style={fill("--hub-surface-sunken")} />
      <rect x="195.3" y="7.3" width="0.3" height="141.4" style={fill("--hub-line-subtle")} />
      <rect x="199" y="12" width="14" height="1.8" rx="0.8" style={fill("--hub-text-primary")} />
      <Lens cx={201.7} cy={27} r={2.7} picture="--hub-positive" />
      <rect x="206" y="26.2" width="18" height="1.5" rx="0.75" style={fill("--hub-text-primary")} />
      <Lens cx={201.7} cy={35} r={2.7} picture="--hub-accent" />
      <rect x="206" y="34.2" width="14" height="1.5" rx="0.75" style={fill("--hub-text-primary")} />
    </svg>
  );
}
