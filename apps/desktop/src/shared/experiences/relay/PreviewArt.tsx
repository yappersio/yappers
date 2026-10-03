// Relay's picker miniature (design-system 11.9): the Relay shell in small --
// the black title bar with the lime slash mark and numbered tabs, the door
// column (the current door lime, the others lime signals), the place card
// and channel rows with the active row's lime bar, the reading surface with
// coloured authors and the chamfered composer, and the peers column with its
// link map. Coloured only by the look's tokens (CSSOM `style` fills); under
// 100 nodes, drawn over the card's baked place thumbnail, which shows through
// the place card and the doors' art (the columns are cut around them).

import type { CSSProperties } from "react";

import type { LookId } from "../../theme/experiences";

function fill(token: string, opacity?: number): CSSProperties {
  return opacity === undefined ? { fill: `var(${token})` } : { fill: `var(${token})`, fillOpacity: opacity };
}

function stroke(token: string, opacity?: number): CSSProperties {
  return { fill: "none", stroke: `var(${token})`, strokeWidth: 1, ...(opacity === undefined ? {} : { strokeOpacity: opacity }) };
}

/** A chamfered box (the cut at the top end corner). */
function door(x: number, y: number, w: number, h: number, cut: number): string {
  return `M${x} ${y}h${w - cut}l${cut} ${cut}v${h - cut}h${-w}Z`;
}

const SIGNALS = [33, 55, 77] as const;
/** The doors' art boxes, from the top: the current door's, then the signals'. */
const DOOR_ART = [17, ...SIGNALS.map((y) => y + 6)] as const;
/** The door column with holes for the doors' art, and the nav column with a hole for the place card. */
const DOOR_COLUMN = `M0 7h16v143h-16Z${DOOR_ART.map((y) => `M2 ${y}v14h13v-14Z`).join("")}`;
const NAV_COLUMN = "M16 7h44v143h-44Z M16 7v26h44v-26Z";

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
      className="hub-has-scope hub-scope-preview-art hub-has-part hub-part-root"
    >
      <rect x="60" y="7" width="134" height="143" style={fill("--hub-surface-reading-solid")} />
      <rect x="0" y="0" width="240" height="7" style={fill("--hub-surface-chrome-solid")} />
      <path d="M2 2h1.5l1.1 1.8L3.5 5.6H2l1.1-1.8z M9 2H7.5L6.4 3.8l1.1 1.8H9L7.9 3.8z" style={fill("--hub-accent")} />
      <rect x="20" y="3" width="8" height="1.4" style={fill("--hub-text-secondary")} />
      <rect x="31" y="3" width="11" height="1.4" style={fill("--hub-text-secondary")} />
      <rect x="45" y="3" width="8" height="1.4" style={fill("--hub-text-secondary")} />
      <rect x="56" y="3" width="9" height="1.4" style={fill("--hub-text-primary")} />
      <rect x="56" y="6" width="9" height="1" style={fill("--hub-accent")} />
      <rect x="68" y="3" width="10" height="1.4" style={fill("--hub-text-secondary")} />
      <rect x="170" y="1.8" width="32" height="3.6" style={fill("--hub-surface-nav-solid")} />
      <rect x="214" y="3" width="3" height="1.4" style={fill("--hub-text-secondary")} />
      <rect x="224" y="3" width="3" height="1.4" style={fill("--hub-text-secondary")} />
      <rect x="233" y="3" width="3" height="1.4" style={fill("--hub-text-secondary")} />

      <path d={DOOR_COLUMN} fillRule="evenodd" style={fill("--hub-surface-chrome-solid")} />
      <path d={door(2, 11, 13, 6, 2)} style={fill("--hub-accent")} />
      <rect x="15.6" y="11" width="0.6" height="20" style={fill("--hub-accent")} />
      {SIGNALS.map((y, index) => (
        <g key={y}>
          <path d={door(2, y, 13, 6, 2)} style={fill("--hub-surface-raised")} />
          <rect x="2" y={y + 6} width="13" height="14" style={fill("--hub-accent", 0.55 - index * 0.12)} />
        </g>
      ))}
      <rect x="2.5" y="100.5" width="12" height="6" style={stroke("--hub-line-default")} />
      <rect x="0" y="147" width="16" height="3" style={fill("--hub-accent", 0.85)} />

      <path d={NAV_COLUMN} fillRule="evenodd" style={fill("--hub-surface-nav-solid")} />
      <rect x="19" y="10" width="14" height="3" style={fill("--hub-surface-chrome-solid", 0.86)} />
      <rect x="19" y="25" width="30" height="5" style={fill("--hub-text-on-art")} />
      <rect x="19" y="38" width="16" height="1.2" style={fill("--hub-text-tertiary")} />
      <rect x="17" y="42" width="41" height="5" style={fill("--hub-accent", 0.12)} />
      <rect x="16" y="42" width="0.8" height="5" style={fill("--hub-accent")} />
      <rect x="21" y="44" width="16" height="1.4" style={fill("--hub-text-primary")} />
      <rect x="21" y="50" width="20" height="1.4" style={fill("--hub-text-secondary")} />
      <rect x="52" y="49.4" width="4" height="2.8" style={fill("--hub-accent")} />
      <rect x="21" y="56" width="14" height="1.4" style={fill("--hub-text-secondary")} />
      <rect x="19" y="63" width="16" height="1.2" style={fill("--hub-text-tertiary")} />
      <rect x="21" y="68" width="22" height="1.4" style={fill("--hub-text-secondary")} />
      <rect x="52" y="67.4" width="4" height="2.8" style={fill("--hub-attention")} />
      <rect x="16" y="140" width="44" height="10" style={fill("--hub-surface-chrome-solid")} />
      <rect x="19" y="142.5" width="5" height="5" style={fill("--hub-accent", 0.35)} />
      <rect x="27" y="143" width="14" height="1.6" style={fill("--hub-text-primary")} />

      <rect x="60" y="7" width="0.4" height="143" style={fill("--hub-line-subtle")} />
      <rect x="64" y="11" width="10" height="1" style={fill("--hub-text-tertiary")} />
      <rect x="64" y="14" width="3" height="4" style={fill("--hub-accent")} />
      <rect x="68" y="14" width="22" height="4" style={fill("--hub-text-primary")} />
      <rect x="61" y="21" width="133" height="0.4" style={fill("--hub-line-subtle")} />
      <rect x="64" y="30" width="6" height="6" style={fill("--hub-attention", 0.35)} />
      <rect x="73" y="30" width="16" height="1.8" style={fill("--hub-attention")} />
      <rect x="73" y="34" width="80" height="1.6" style={fill("--hub-text-body")} />
      <rect x="73" y="38" width="60" height="1.6" style={fill("--hub-text-body")} />
      <rect x="64" y="48" width="6" height="6" style={fill("--hub-info", 0.35)} />
      <rect x="73" y="48" width="18" height="1.8" style={fill("--hub-info")} />
      <rect x="73" y="52" width="70" height="1.6" style={fill("--hub-text-body")} />
      <rect x="73" y="57" width="10" height="4" style={fill("--hub-accent", 0.1)} />
      <rect x="64" y="72" width="6" height="6" style={fill("--hub-warning", 0.35)} />
      <rect x="73" y="72" width="16" height="1.8" style={fill("--hub-warning")} />
      <rect x="73" y="76" width="84" height="1.6" style={fill("--hub-text-body")} />
      <rect x="73" y="82" width="52" height="8" style={fill("--hub-surface-raised")} />
      <rect x="64" y="96" width="6" height="6" style={fill("--hub-accent", 0.35)} />
      <rect x="73" y="96" width="14" height="1.8" style={fill("--hub-accent")} />
      <rect x="73" y="100" width="66" height="1.6" style={fill("--hub-text-body")} />
      <path d="M64 132h124l4 4v6h-128Z" style={fill("--hub-surface-raised")} />
      <path d="M64 132h124l4 4v6h-128Z" style={stroke("--hub-line-default")} />
      <path d="M182 133.5h6l1.5 1.5v5.5h-7.5Z" style={fill("--hub-accent")} />

      <rect x="194" y="7" width="46" height="143" style={fill("--hub-surface-aside-solid")} />
      <rect x="194" y="7" width="0.4" height="143" style={fill("--hub-line-subtle")} />
      <rect x="197" y="12" width="18" height="3" style={fill("--hub-text-primary")} />
      <rect x="228" y="11" width="9" height="4" style={fill("--hub-accent")} />
      <rect x="197" y="21" width="40" height="27" style={fill("--hub-surface-reading-solid")} />
      <path d="M217 34L203 27M217 34L205 43M217 34L227 26" style={stroke("--hub-accent", 0.6)} />
      <path d="M217 34L224 30L229 41" style={stroke("--hub-warning", 0.9)} />
      <rect x="215" y="32" width="4" height="4" style={fill("--hub-accent")} />
      <rect x="201.5" y="25.5" width="3" height="3" style={fill("--hub-attention")} />
      <rect x="203.5" y="41.5" width="3" height="3" style={fill("--hub-info")} />
      <rect x="227.5" y="39.5" width="3" height="3" style={fill("--hub-warning")} />
      <rect x="225.5" y="24.5" width="3" height="3" style={fill("--hub-voice-live")} />
      <rect x="197" y="54" width="5" height="5" style={fill("--hub-accent", 0.35)} />
      <rect x="205" y="55" width="18" height="1.6" style={fill("--hub-text-primary")} />
      <rect x="197" y="63" width="5" height="5" style={fill("--hub-attention", 0.35)} />
      <rect x="205" y="64" width="16" height="1.6" style={fill("--hub-text-primary")} />
      <rect x="197" y="72" width="5" height="5" style={fill("--hub-info", 0.35)} />
      <rect x="205" y="73" width="20" height="1.6" style={fill("--hub-text-primary")} />
      <rect x="194" y="140" width="46" height="10" style={fill("--hub-surface-chrome-solid")} />
    </svg>
  );
}
