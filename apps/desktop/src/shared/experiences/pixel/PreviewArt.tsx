// Pixel City's picker miniature (design-system 11.9): the city shell in
// small -- the skyline bar with its stepped horizon, the landmarks standing
// on it (the current one on a cream sign under its light column), the home
// dome and the dock plate; below, the pale nav column with the place header
// and its plate, the framed open channel, the warm reading page with sprite
// squares and text lines, the framed composer with its send block, and the
// members column. Every edge is square; coloured only by the look's tokens
// (CSSOM `style` fills); well under 150 nodes.

import type { CSSProperties } from "react";

import type { LookId } from "../../theme/experiences";

function fill(token: string, opacity?: number): CSSProperties {
  return opacity === undefined ? { fill: `var(${token})` } : { fill: `var(${token})`, fillOpacity: opacity };
}

/** The landmarks on the bar: x, width and height in miniature units. */
const LANDMARKS = [
  [60, 3, 9],
  [72, 5, 6],
  [84, 4, 7],
  [96, 5, 4],
  [108, 3, 8],
] as const;

const MESSAGES = [58, 74, 90, 106] as const;
const MEMBERS = [30, 40, 50, 60, 70] as const;

export function PreviewArt({ look }: { look: LookId }) {
  return (
    <svg
      aria-hidden="true"
      data-scope="preview-art"
      data-part="root"
      data-look={look}
      focusable="false"
      viewBox="0 0 240 150"
      preserveAspectRatio="xMidYMid slice"
      shapeRendering="crispEdges"
      className="hub-has-scope hub-scope-preview-art hub-has-part hub-part-root"
    >
      <rect x="0" y="0" width="240" height="14" style={fill("--hub-surface-chrome-solid")} />
      <rect x="0" y="4" width="240" height="4" style={fill("--hub-accent", 0.35)} />
      <rect x="0" y="12" width="240" height="2" style={fill("--hub-text-primary", 0.5)} />
      <rect x="4" y="5" width="6" height="7" style={fill("--hub-surface-raised")} />
      <rect x="14" y="3" width="26" height="6" style={fill("--hub-surface-raised", 0.94)} />
      {LANDMARKS.map(([x, w, h], index) => (
        <rect key={x} x={x} y={12 - h} width={w} height={h} style={fill(index === 0 ? "--hub-attention" : "--hub-surface-raised", 0.9)} />
      ))}
      <rect x="56" y="0" width="11" height="12" style={fill("--hub-arrival-tint", 0.45)} />
      <rect x="56" y="10" width="11" height="3" style={fill("--hub-arrival-tint")} />
      <rect x="182" y="3" width="30" height="5" style={fill("--hub-surface-raised", 0.94)} />

      <rect x="0" y="14" width="48" height="136" style={fill("--hub-surface-nav-solid")} />
      <rect x="0" y="14" width="48" height="22" style={fill("--hub-accent", 0.55)} />
      <rect x="0" y="30" width="48" height="6" style={fill("--hub-text-primary", 0.35)} />
      <rect x="3" y="29" width="22" height="5" style={fill("--hub-arrival-tint")} />
      <rect x="4" y="42" width="30" height="2" style={fill("--hub-text-tertiary")} />
      <rect x="3" y="48" width="42" height="6" style={fill("--hub-surface-raised")} />
      <rect x="2" y="48" width="1" height="6" style={fill("--hub-text-primary")} />
      <rect x="45" y="48" width="1" height="6" style={fill("--hub-text-primary")} />
      <rect x="6" y="50" width="18" height="2" style={fill("--hub-text-primary")} />
      <rect x="6" y="58" width="24" height="2" style={fill("--hub-text-secondary")} />
      <rect x="6" y="64" width="20" height="2" style={fill("--hub-text-secondary")} />
      <rect x="6" y="70" width="26" height="2" style={fill("--hub-text-secondary")} />
      <rect x="0" y="140" width="48" height="10" style={fill("--hub-surface-sunken")} />

      <rect x="48" y="14" width="152" height="136" style={fill("--hub-surface-reading-solid")} />
      <rect x="48" y="23" width="152" height="1" style={fill("--hub-line-default")} />
      <rect x="54" y="17" width="24" height="3" style={fill("--hub-text-primary")} />
      {MESSAGES.map((y, index) => (
        <g key={y}>
          <rect x="54" y={y - 26} width="7" height="7" style={fill("--hub-accent", 0.4 + index * 0.12)} />
          <rect x="65" y={y - 26} width="20" height="2" style={fill("--hub-text-primary")} />
          <rect x="65" y={y - 22} width={60 + (index % 2) * 30} height="2" style={fill("--hub-text-body", 0.7)} />
        </g>
      ))}
      <rect x="54" y="134" width="140" height="10" style={fill("--hub-surface-raised")} />
      <rect x="53" y="133" width="142" height="1" style={fill("--hub-text-primary")} />
      <rect x="53" y="144" width="142" height="1" style={fill("--hub-text-primary")} />
      <rect x="183" y="136" width="9" height="6" style={fill("--hub-accent")} />

      <rect x="200" y="14" width="40" height="136" style={fill("--hub-surface-aside-solid")} />
      <rect x="200" y="14" width="1" height="136" style={fill("--hub-line-subtle")} />
      {MEMBERS.map((y) => (
        <g key={y}>
          <rect x="205" y={y - 4} width="5" height="5" style={fill("--hub-attention", 0.55)} />
          <rect x="213" y={y - 3} width="20" height="2" style={fill("--hub-text-secondary")} />
        </g>
      ))}
    </svg>
  );
}
