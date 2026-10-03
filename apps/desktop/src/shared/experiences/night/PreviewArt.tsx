// Night Transit picker miniature (design-system 11.9): the route bar with
// its stations on a line, the nav column with the channel line and its
// stops (one open), the stage with two message groups and the composer, and
// the peers column with its small metro map. Every fill reads the look's
// tokens through CSSOM `style`; 62 nodes.

import type { CSSProperties } from "react";

import type { LookId } from "../../theme/experiences";

function fill(token: string, opacity?: number): CSSProperties {
  return opacity === undefined ? { fill: `var(${token})` } : { fill: `var(${token})`, fillOpacity: opacity };
}

function stroke(token: string, width: number, opacity?: number): CSSProperties {
  return { fill: "none", stroke: `var(${token})`, strokeWidth: width, ...(opacity === undefined ? {} : { strokeOpacity: opacity }) };
}

const STATIONS = [
  { x: 64, token: "--hub-accent" },
  { x: 92, token: "--hub-attention" },
  { x: 120, token: "--hub-link-mailbox" },
  { x: 148, token: "--hub-danger-ink" },
] as const;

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
      <rect x="0" y="0" width="240" height="14" style={fill("--hub-surface-chrome-solid", 0.8)} />
      <circle cx="9" cy="7" r="3.5" style={stroke("--hub-accent", 1.5)} />
      <rect x="15" y="5.5" width="12" height="3" rx="1" style={fill("--hub-text-primary")} />
      <rect x="54" y="6.5" width="104" height="1" style={fill("--hub-line-strong")} />
      {STATIONS.map((station, index) => (
        <g key={station.x}>
          <circle cx={station.x} cy="7" r={index === 0 ? 4 : 3.2} style={fill("--hub-surface-sunken")} />
          <circle cx={station.x} cy="7" r={index === 0 ? 4 : 3.2} style={stroke(station.token, index === 0 ? 1.4 : 1)} />
        </g>
      ))}
      <rect x="64" y="3" width="22" height="8" rx="4" style={fill("--hub-accent", 0.16)} />
      <rect x="196" y="4" width="36" height="6" rx="2" style={fill("--hub-field-bg")} />

      <rect x="3" y="17" width="58" height="130" rx="5" style={fill("--hub-surface-nav-solid", 0.94)} />
      <rect x="3" y="17" width="58" height="26" rx="5" style={fill("--hub-accent", 0.22)} />
      <circle cx="10" cy="36" r="3.5" style={stroke("--hub-accent", 1.2)} />
      <rect x="16" y="34" width="30" height="4" rx="1" style={fill("--hub-text-primary")} />
      <rect x="8.5" y="46" width="1.6" height="92" style={fill("--hub-accent", 0.5)} />
      {[54, 64, 74, 84, 96, 106].map((y, index) => (
        <g key={y}>
          <circle cx="9.3" cy={y} r={index === 2 ? 3 : 2.3} style={fill(index === 2 ? "--hub-text-primary" : "--hub-surface-reading-solid")} />
          <circle cx="9.3" cy={y} r={index === 2 ? 3 : 2.3} style={stroke("--hub-accent", 1)} />
          <rect x="15" y={y - 1.5} width={index === 2 ? 26 : 20 + (index % 3) * 5} height="3" rx="1" style={fill(index === 2 ? "--hub-text-primary" : "--hub-text-secondary")} />
        </g>
      ))}
      <circle cx="54" cy="84" r="3" style={fill("--hub-attention")} />

      <rect x="64" y="17" width="126" height="130" rx="5" style={fill("--hub-surface-reading-solid", 0.94)} />
      <circle cx="72" cy="26" r="4" style={stroke("--hub-accent", 1.2)} />
      <rect x="79" y="24" width="28" height="4" rx="1" style={fill("--hub-text-primary")} />
      <rect x="64" y="35" width="126" height="0.6" style={fill("--hub-line-default")} />
      <circle cx="74" cy="50" r="6" style={fill("--hub-accent", 0.7)} />
      <rect x="84" y="45" width="30" height="3.5" rx="1" style={fill("--hub-accent-ink")} />
      <rect x="84" y="52" width="92" height="3" rx="1" style={fill("--hub-text-body", 0.8)} />
      <rect x="84" y="58" width="70" height="3" rx="1" style={fill("--hub-text-body", 0.8)} />
      <circle cx="74" cy="78" r="6" style={fill("--hub-attention", 0.7)} />
      <rect x="84" y="73" width="26" height="3.5" rx="1" style={fill("--hub-attention-ink")} />
      <rect x="84" y="80" width="84" height="3" rx="1" style={fill("--hub-text-body", 0.8)} />
      <rect x="70" y="130" width="114" height="11" rx="4" style={fill("--hub-surface-raised")} />
      <rect x="170" y="132" width="11" height="7" rx="2" style={fill("--hub-accent", 0.3)} />

      <rect x="193" y="17" width="44" height="130" rx="5" style={fill("--hub-surface-aside-solid", 0.94)} />
      <path d="M198 46 H203 L210 36 H232" style={stroke("--hub-accent", 1.6)} />
      <path d="M198 46 H232" style={stroke("--hub-attention", 1.6)} />
      <path d="M198 46 H203 L210 56 H232" style={{ ...stroke("--hub-warning", 1.4), strokeDasharray: "1.5 2" }} />
      <circle cx="198" cy="46" r="2.6" style={fill("--hub-text-primary")} />
      <circle cx="222" cy="36" r="1.8" style={fill("--hub-surface-reading-solid")} />
      <circle cx="222" cy="46" r="1.8" style={fill("--hub-surface-reading-solid")} />
      <circle cx="226" cy="56" r="1.8" style={fill("--hub-surface-reading-solid")} />
      {[74, 86, 98].map((y) => (
        <g key={y}>
          <circle cx="200" cy={y} r="3.5" style={fill("--hub-accent", 0.55)} />
          <rect x="206" y={y - 1.5} width="24" height="3" rx="1" style={fill("--hub-text-body", 0.8)} />
        </g>
      ))}
      <rect x="196" y="126" width="38" height="16" rx="3" style={fill("--hub-surface-sunken")} />
      <circle cx="202" cy="134" r="2" style={fill("--hub-positive")} />
    </svg>
  );
}
