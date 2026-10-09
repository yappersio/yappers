// Horizon's picker miniature on a phone (mobile overhaul): the phone as the kit draws it -- the
// world's sky behind Home with the limb under the app bar, the coordinates hero, smoked cards,
// and the globe rising under the tabs with the current tab's beacon on its crown. Eager, about 40
// nodes, coloured only by the look's tokens.

import { useId, type CSSProperties } from "react";

import type { LookId } from "../../theme/experiences";

function fill(token: string, opacity?: number): CSSProperties {
  return opacity === undefined ? { fill: `var(${token})` } : { fill: `var(${token})`, fillOpacity: opacity };
}

function stroke(token: string, width: number, opacity = 1): CSSProperties {
  return { fill: "none", stroke: `var(${token})`, strokeWidth: width, strokeOpacity: opacity };
}

export function PhonePreviewArt({ look }: { look: LookId }) {
  const sky = `${useId()}-sky`;
  return (
    <svg aria-hidden="true" data-scope="preview-art" data-part="root" data-look={look} data-form="phone"
      focusable="false" viewBox="0 0 100 120" preserveAspectRatio="xMidYMid slice"
      className="hub-has-scope hub-scope-preview-art hub-has-part hub-part-root">
      <defs>
        <linearGradient id={sky} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="var(--hub-accent)" stopOpacity="0.55" />
          <stop offset="0.6" stopColor="var(--hub-surface-reading-solid)" stopOpacity="0.4" />
          <stop offset="1" stopColor="var(--hub-surface-reading-solid)" />
        </linearGradient>
      </defs>
      <rect width="100" height="120" style={fill("--hub-surface-reading-solid")} />
      <rect y="16" width="100" height="86" fill={`url(#${sky})`} />
      <rect width="100" height="16" style={fill("--hub-surface-chrome-solid")} />
      <rect x="6" y="6" width="18" height="2.6" rx="1" style={fill("--hub-text-primary")} />
      <path d="M -4 17 Q 50 10 104 17" style={stroke("--hub-accent", 2, 0.25)} />
      <path d="M -4 17 Q 50 10 104 17" style={stroke("--hub-text-primary", 0.5, 0.9)} />
      <rect x="5" y="21" width="90" height="30" rx="6" style={fill("--hub-surface-raised", 0.85)} />
      <path d="M 5 36 Q 50 30 95 36" style={stroke("--hub-text-primary", 0.4, 0.8)} />
      <rect x="9" y="39" width="26" height="1.4" style={fill("--hub-text-secondary")} />
      <circle cx="13" cy="45.5" r="3" style={fill("--hub-accent")} />
      <rect x="19" y="44.5" width="20" height="2" rx="1" style={fill("--hub-text-primary")} />
      {[56, 67, 78].map((y) => (
        <g key={y}>
          <rect x="5" y={y} width="90" height="9" rx="3" style={fill("--hub-surface-raised", 0.7)} />
          <circle cx="11" cy={y + 4.5} r="2.6" style={fill("--hub-text-tertiary")} />
          <rect x="17" y={y + 2.4} width="30" height="1.6" style={fill("--hub-text-primary")} />
          <rect x="17" y={y + 5.4} width="44" height="1.2" style={fill("--hub-text-tertiary")} />
        </g>
      ))}
      <path d="M -2 108 Q 50 92 102 108 L 102 120 L -2 120 Z" style={fill("--hub-surface-nav-solid")} />
      <path d="M -2 108 Q 50 92 102 108" style={stroke("--hub-accent", 2, 0.25)} />
      <path d="M -2 108 Q 50 92 102 108" style={stroke("--hub-text-primary", 0.5, 0.9)} />
      <circle cx="13.5" cy="105" r="5" style={fill("--hub-accent", 0.18)} />
      <circle cx="13.5" cy="103.6" r="0.9" style={fill("--hub-text-primary")} />
      {[13.5, 38.5, 62.5, 86.5].map((x, index) => (
        <rect key={x} x={x - 2.5} y="108" width="5" height="4" rx="1"
          style={fill(index === 0 ? "--hub-text-primary" : "--hub-text-secondary")} />
      ))}
    </svg>
  );
}
