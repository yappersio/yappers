// The look picker's miniature on the phone: the phone shell in small, not a desktop window -- the
// app bar with its accent detail, a channel's messages with the look's author and accent colours,
// the composer, and the tab bar with the current tab's marker. Coloured only by the look's tokens
// (the card's `hub-look-*` class sets them), so each card shows that look's own phone rendition.

import type { CSSProperties } from "react";

import type { LookId } from "../experiences";

function fill(token: string, opacity?: number): CSSProperties {
  return opacity === undefined ? { fill: `var(${token})` } : { fill: `var(${token})`, fillOpacity: opacity };
}

/** One message: an avatar, the author line and one or two text lines. */
const MESSAGES = [
  { y: 26, author: "--hub-accent", width: 22, lines: [46, 30] },
  { y: 50, author: "--hub-text-primary", width: 18, lines: [40] },
  { y: 68, author: "--hub-accent-ink", width: 26, lines: [52, 22] },
] as const;

export function PhonePreviewArt({ look }: { look: LookId }) {
  return (
    <svg
      aria-hidden="true"
      data-scope="preview-art"
      data-part="root"
      data-look={look}
      data-form="phone"
      focusable="false"
      viewBox="0 0 100 120"
      preserveAspectRatio="xMidYMid slice"
      className="hub-has-scope hub-scope-preview-art hub-has-part hub-part-root"
    >
      <rect x="0" y="0" width="100" height="120" style={fill("--hub-surface-reading-solid")} />
      <rect x="0" y="0" width="100" height="16" style={fill("--hub-surface-chrome-solid")} />
      <rect x="6" y="6.5" width="6" height="1.2" style={fill("--hub-text-secondary")} />
      <rect x="6" y="9" width="6" height="1.2" style={fill("--hub-text-secondary")} />
      <rect x="16" y="6" width="26" height="2.4" style={fill("--hub-text-primary")} />
      <rect x="16" y="10" width="18" height="1.2" style={fill("--hub-text-tertiary")} />
      <rect x="84" y="14.6" width="4" height="1.4" style={fill("--hub-accent")} />
      <rect x="89.5" y="14.6" width="4" height="1.4" style={fill("--hub-accent", 0.6)} />
      <rect x="0" y="16" width="100" height="0.6" style={fill("--hub-line-strong")} />
      {MESSAGES.map((message) => (
        <g key={message.y}>
          <circle cx="10" cy={message.y + 3} r="3.6" style={fill("--hub-surface-raised")} />
          <rect x="17" y={message.y} width={message.width} height="2.2" style={fill(message.author)} />
          <rect x={19 + message.width} y={message.y + 0.4} width="7" height="1.4" style={fill("--hub-text-tertiary")} />
          {message.lines.map((width, index) => (
            <rect key={width} x="17" y={message.y + 5 + index * 4} width={width} height="1.6"
              style={fill("--hub-text-body")} />
          ))}
        </g>
      ))}
      <rect x="5" y="88" width="90" height="9" rx="2" style={fill("--hub-field-bg")} />
      <rect x="9" y="91.8" width="30" height="1.4" style={fill("--hub-text-placeholder")} />
      <rect x="85" y="89.5" width="8" height="6" rx="1.5" style={fill("--hub-action-primary-bg")} />
      <rect x="0" y="101" width="100" height="19" style={fill("--hub-surface-nav-solid")} />
      <rect x="0" y="101" width="100" height="0.6" style={fill("--hub-line-strong")} />
      <rect x="3" y="103" width="21" height="14" rx="2" style={fill("--hub-accent", 0.18)} />
      {[13.5, 38.5, 62.5, 86.5].map((x, index) => (
        <g key={x}>
          <rect x={x - 2.5} y="106" width="5" height="4" rx="1"
            style={fill(index === 0 ? "--hub-accent-ink" : "--hub-text-secondary")} />
          <rect x={x - 4} y="112.5" width="8" height="1.2"
            style={fill(index === 0 ? "--hub-accent-ink" : "--hub-text-tertiary")} />
        </g>
      ))}
    </svg>
  );
}
