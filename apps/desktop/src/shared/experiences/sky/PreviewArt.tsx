// Open Sky's picker miniature (design-system 11.9, 4.1): the sky bar's glass
// pills and round place windows floating over the baked place thumbnail,
// then the paper sheets with the world in their gutters: the cream nav sheet
// with three rows (one raised), the white stage with two message groups and a
// composer, and the cream context card. Coloured by the look's tokens through
// `style` fills, so it always matches the card's look; 58 nodes.

import type { CSSProperties } from "react";

import type { LookId } from "../../theme/experiences";

function fill(token: string, opacity?: number): CSSProperties {
  return opacity === undefined ? { fill: `var(${token})` } : { fill: `var(${token})`, fillOpacity: opacity };
}

function ring(token: string, width: number): CSSProperties {
  return { fill: "none", stroke: `var(${token})`, strokeWidth: width };
}

export function PreviewArt({ look }: { look: "sky-light" | "sky-dark" | LookId }) {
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
      {/* sky bar: home window, rule, places, search, destinations, window controls */}
      <circle cx="9" cy="8" r="5" style={fill("--hub-surface-chrome")} />
      <rect x="17" y="4.5" width="0.6" height="7" style={fill("--hub-surface-raised", 0.55)} />
      <circle cx="26" cy="8" r="5.4" style={fill("--hub-accent")} />
      <circle cx="26" cy="8" r="5.4" style={ring("--hub-surface-raised", 1)} />
      <circle cx="26" cy="15.4" r="0.8" style={fill("--hub-surface-raised")} />
      <circle cx="38" cy="8" r="4.6" style={fill("--hub-attention", 0.85)} />
      <circle cx="38" cy="8" r="4.6" style={ring("--hub-surface-raised", 0.8)} />
      <circle cx="49" cy="8" r="4.6" style={fill("--hub-accent-pressed")} />
      <circle cx="49" cy="8" r="4.6" style={ring("--hub-surface-raised", 0.8)} />
      <circle cx="60" cy="8" r="4.6" style={fill("--hub-positive")} />
      <circle cx="60" cy="8" r="4.6" style={ring("--hub-surface-raised", 0.8)} />
      <circle cx="41.5" cy="4.2" r="1.8" style={fill("--hub-attention")} />
      <rect x="98" y="3.5" width="50" height="9" rx="4.5" style={fill("--hub-surface-chrome")} />
      <circle cx="104" cy="8" r="1.6" style={ring("--hub-text-tertiary", 0.7)} />
      <rect x="108" y="7.2" width="24" height="1.6" rx="0.8" style={fill("--hub-text-tertiary")} />
      <rect x="172" y="3" width="36" height="10" rx="5" style={fill("--hub-surface-chrome")} />
      <circle cx="179" cy="8" r="2" style={fill("--hub-text-secondary")} />
      <circle cx="188" cy="8" r="2" style={fill("--hub-text-secondary")} />
      <circle cx="197" cy="8" r="2" style={fill("--hub-text-secondary")} />
      <circle cx="201" cy="5.2" r="1.3" style={fill("--hub-attention")} />
      <rect x="211" y="3.5" width="25" height="9" rx="4.5" style={fill("--hub-surface-chrome")} />
      <rect x="215" y="7.5" width="4" height="1" style={fill("--hub-text-secondary")} />
      <rect x="222" y="6" width="3.5" height="3.5" rx="0.6" style={ring("--hub-text-secondary", 0.7)} />
      <rect x="229" y="7.5" width="4" height="1" style={fill("--hub-text-secondary")} />

      {/* nav sheet */}
      <rect x="2.5" y="17.5" width="46" height="130" rx="4" style={fill("--hub-surface-nav-solid")} />
      <rect x="6" y="22" width="24" height="3.4" rx="1" style={fill("--hub-text-primary")} />
      <circle cx="7" cy="29" r="1" style={fill("--hub-positive")} />
      <rect x="9.5" y="28.3" width="18" height="1.4" rx="0.7" style={fill("--hub-text-tertiary")} />
      <rect x="5" y="33" width="41" height="5.5" rx="1.6" style={fill("--hub-accent-soft")} />
      <rect x="6" y="44" width="16" height="1.4" rx="0.7" style={fill("--hub-text-tertiary")} />
      <rect x="9" y="49" width="22" height="2" rx="1" style={fill("--hub-text-secondary")} />
      <rect x="5" y="54" width="41" height="6" rx="1.6" style={fill("--hub-surface-raised")} />
      <rect x="9" y="56" width="20" height="2" rx="1" style={fill("--hub-text-primary")} />
      <rect x="9" y="64" width="18" height="2" rx="1" style={fill("--hub-text-secondary")} />
      <circle cx="42" cy="65" r="2" style={fill("--hub-attention")} />
      <rect x="5" y="136" width="41" height="9" rx="2.4" style={fill("--hub-surface-raised")} />
      <circle cx="10" cy="140.5" r="2.8" style={fill("--hub-accent")} />
      <rect x="15" y="139.5" width="16" height="2" rx="1" style={fill("--hub-text-primary")} />

      {/* stage sheet */}
      <rect x="50.5" y="17.5" width="143" height="130" rx="4" style={fill("--hub-surface-reading-solid")} />
      <rect x="56" y="22.5" width="26" height="3.2" rx="1" style={fill("--hub-text-primary")} />
      <rect x="50.5" y="28.5" width="143" height="0.5" style={fill("--hub-line-default")} />
      <circle cx="60" cy="40" r="4.2" style={fill("--hub-attention")} />
      <rect x="67" y="36.5" width="22" height="2.4" rx="1" style={fill("--hub-text-primary")} />
      <rect x="67" y="41" width="90" height="2" rx="1" style={fill("--hub-text-tertiary")} />
      <rect x="67" y="45" width="64" height="2" rx="1" style={fill("--hub-text-tertiary")} />
      <circle cx="60" cy="58" r="4.2" style={fill("--hub-accent")} />
      <rect x="67" y="54.5" width="18" height="2.4" rx="1" style={fill("--hub-text-primary")} />
      <rect x="67" y="59" width="80" height="2" rx="1" style={fill("--hub-text-tertiary")} />
      <rect x="54" y="136" width="136" height="8" rx="2.4" style={fill("--hub-surface-raised")} />
      <rect x="54" y="136" width="136" height="8" rx="2.4" style={ring("--hub-line-default", 0.4)} />
      <rect x="183" y="137.3" width="5.4" height="5.4" rx="1.6" style={fill("--hub-accent-soft")} />

      {/* context card */}
      <rect x="195.5" y="17.5" width="42" height="84" rx="4" style={fill("--hub-surface-aside-solid")} />
      <rect x="199" y="22.5" width="18" height="2.6" rx="1" style={fill("--hub-text-primary")} />
      <circle cx="201.5" cy="33" r="2.6" style={fill("--hub-attention")} />
      <rect x="206" y="32" width="20" height="2" rx="1" style={fill("--hub-text-secondary")} />
      <circle cx="201.5" cy="41" r="2.6" style={fill("--hub-accent")} />
      <rect x="206" y="40" width="24" height="2" rx="1" style={fill("--hub-text-secondary")} />
      <circle cx="201.5" cy="49" r="2.6" style={fill("--hub-positive")} />
      <rect x="206" y="48" width="16" height="2" rx="1" style={fill("--hub-text-secondary")} />
    </svg>
  );
}
