// Horizon's picker miniature (design-system 11.9, 4.4): the world's sky over
// the globe's limb with five beacons standing on the arc (the focused one
// larger, with its halo), the vertical ornament at the left edge, and the
// three smoked-glass panels floating over the world: the nav with its rows,
// the stage with two message groups and the composer pill, and the members
// column. Coloured by the look's tokens through `style` fills, so it always
// matches the card's look; 68 nodes.

import type { CSSProperties } from "react";

import type { LookId } from "../../theme/experiences";

function fill(token: string, opacity?: number): CSSProperties {
  return opacity === undefined
    ? { fill: `var(${token})` }
    : { fill: `var(${token})`, fillOpacity: opacity };
}

function stroke(token: string, width: number, opacity = 1): CSSProperties {
  return { fill: "none", stroke: `var(${token})`, strokeWidth: width, strokeOpacity: opacity };
}

/** The limb: an arc of the globe across the miniature, its apex at y 9. */
const LIMB = "M-6 16 A 540 540 0 0 1 246 16";

export function PreviewArt({ look }: { look: "horizon-dark" | LookId }) {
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
      {/* the world: sky, a haze band and the limb */}
      <rect x="0" y="0" width="240" height="150" style={fill("--hub-bg-window")} />
      <rect x="0" y="0" width="240" height="70" style={fill("--hub-accent-pressed", 0.55)} />
      <rect x="0" y="0" width="240" height="26" style={fill("--hub-accent", 0.35)} />
      <path d={`${LIMB} L246 150 L-6 150 Z`} style={fill("--hub-bg-window", 0.55)} />
      <path d={LIMB} style={stroke("--hub-accent", 3, 0.3)} />
      <path d={LIMB} style={stroke("--hub-badge-dot", 0.7, 0.9)} />

      {/* beacons on the arc */}
      <circle cx="120" cy="9" r="9" style={fill("--hub-badge-dot", 0.25)} />
      <circle cx="120" cy="9" r="5.2" style={fill("--hub-accent-pressed")} />
      <circle cx="120" cy="9" r="5.2" style={stroke("--hub-text-primary", 0.7, 0.8)} />
      <circle cx="120" cy="9" r="7.4" style={stroke("--hub-accent", 0.4, 0.8)} />
      <circle cx="89" cy="10.3" r="3.6" style={fill("--hub-attention", 0.85)} />
      <circle cx="89" cy="10.3" r="3.6" style={stroke("--hub-text-primary", 0.5, 0.6)} />
      <circle cx="151" cy="10.3" r="3.6" style={fill("--hub-positive", 0.8)} />
      <circle cx="151" cy="10.3" r="3.6" style={stroke("--hub-text-primary", 0.5, 0.6)} />
      <circle cx="66" cy="12.6" r="2.8" style={fill("--hub-info", 0.7)} />
      <circle cx="174" cy="12.6" r="2.8" style={fill("--hub-warning", 0.7)} />
      <circle cx="93" cy="7" r="1.5" style={fill("--hub-attention")} />
      <rect x="110" y="17" width="20" height="1.4" rx="0.7" style={fill("--hub-text-primary", 0.9)} />

      {/* the top pills */}
      <rect x="4" y="3" width="10" height="4" rx="2" style={fill("--hub-text-primary", 0.9)} />
      <rect x="17" y="2.5" width="26" height="5.5" rx="2.75" style={fill("--hub-surface-chrome-solid", 0.7)} />
      <circle cx="47" cy="5.25" r="2.75" style={fill("--hub-surface-chrome-solid", 0.7)} />
      <rect x="196" y="2.5" width="22" height="5.5" rx="2.75" style={fill("--hub-surface-chrome-solid", 0.7)} />
      <circle cx="200" cy="5.25" r="1" style={fill("--hub-positive")} />

      {/* the ornament */}
      <rect x="2.5" y="58" width="9" height="56" rx="4.5" style={fill("--hub-surface-nav-solid", 0.8)} />
      <circle cx="7" cy="64" r="2" style={fill("--hub-text-secondary")} />
      <circle cx="7" cy="72" r="3" style={fill("--hub-surface-selected")} />
      <circle cx="7" cy="72" r="2" style={fill("--hub-text-primary")} />
      <circle cx="7" cy="80" r="2" style={fill("--hub-text-secondary")} />
      <circle cx="7" cy="88" r="2" style={fill("--hub-text-secondary")} />
      <circle cx="7" cy="96" r="2" style={fill("--hub-text-secondary")} />
      <circle cx="7" cy="108" r="2" style={fill("--hub-text-secondary")} />

      {/* the nav */}
      <rect x="14" y="24" width="44" height="124" rx="5" style={fill("--hub-surface-nav-solid", 0.82)} />
      <rect x="18" y="28" width="22" height="3.4" rx="1" style={fill("--hub-text-primary")} />
      <rect x="18" y="33.5" width="16" height="1.3" rx="0.6" style={fill("--hub-text-tertiary")} />
      <circle cx="19" cy="38" r="0.9" style={fill("--hub-positive")} />
      <rect x="21" y="37.4" width="14" height="1.3" rx="0.6" style={fill("--hub-text-secondary")} />
      <rect x="16" y="46" width="40" height="5.5" rx="1.8" style={fill("--hub-surface-selected")} />
      <rect x="20" y="48" width="18" height="1.6" rx="0.8" style={fill("--hub-text-primary")} />
      <rect x="20" y="55.5" width="16" height="1.6" rx="0.8" style={fill("--hub-text-primary")} />
      <circle cx="52" cy="56.3" r="1.6" style={fill("--hub-attention")} />
      <rect x="20" y="62" width="22" height="1.6" rx="0.8" style={fill("--hub-text-secondary")} />
      <rect x="20" y="68.5" width="18" height="1.6" rx="0.8" style={fill("--hub-text-secondary")} />
      <rect x="16" y="137" width="40" height="8" rx="3" style={fill("--hub-surface-raised")} />
      <circle cx="21" cy="141" r="2.4" style={fill("--hub-accent")} />

      {/* the stage */}
      <rect x="61" y="24" width="124" height="124" rx="5" style={fill("--hub-surface-reading-solid", 0.9)} />
      <rect x="66" y="28.5" width="5" height="5" rx="1.5" style={fill("--hub-surface-raised")} />
      <rect x="74" y="30" width="18" height="2.4" rx="1" style={fill("--hub-text-primary")} />
      <rect x="148" y="29" width="22" height="4" rx="2" style={fill("--hub-field-bg")} />
      <circle cx="69" cy="56" r="3.4" style={fill("--hub-attention")} />
      <rect x="75" y="53" width="20" height="2" rx="1" style={fill("--hub-text-primary")} />
      <rect x="75" y="57.5" width="80" height="1.8" rx="0.9" style={fill("--hub-text-body", 0.7)} />
      <circle cx="69" cy="75" r="3.4" style={fill("--hub-accent-pressed")} />
      <rect x="75" y="72" width="16" height="2" rx="1" style={fill("--hub-text-primary")} />
      <rect x="75" y="76.5" width="70" height="1.8" rx="0.9" style={fill("--hub-text-body", 0.7)} />
      <rect x="75" y="80.5" width="46" height="1.8" rx="0.9" style={fill("--hub-text-body", 0.7)} />
      <rect x="65" y="134" width="116" height="10" rx="5" style={fill("--hub-surface-raised")} />
      <circle cx="176" cy="139" r="3.4" style={fill("--hub-accent-pressed")} />

      {/* the members column */}
      <rect x="188" y="24" width="48" height="124" rx="5" style={fill("--hub-surface-aside-solid", 0.82)} />
      <rect x="192" y="28.5" width="18" height="2.4" rx="1" style={fill("--hub-text-primary")} />
      <circle cx="195" cy="40" r="2.6" style={fill("--hub-attention")} />
      <rect x="200" y="39" width="22" height="1.8" rx="0.9" style={fill("--hub-text-secondary")} />
      <circle cx="195" cy="48" r="2.6" style={fill("--hub-positive")} />
      <rect x="200" y="47" width="18" height="1.8" rx="0.9" style={fill("--hub-text-secondary")} />
      <circle cx="195" cy="56" r="2.6" style={fill("--hub-info")} />
      <rect x="200" y="55" width="20" height="1.8" rx="0.9" style={fill("--hub-text-secondary")} />
      <rect x="191" y="126" width="42" height="18" rx="4" style={fill("--hub-surface-raised")} />
      <circle cx="199" cy="135" r="2.2" style={fill("--hub-accent")} />
    </svg>
  );
}
