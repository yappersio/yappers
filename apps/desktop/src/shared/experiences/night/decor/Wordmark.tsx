// Night Transit wordmark (design-system 4.2; the mockup's `.brand`): the
// ring mark -- a gradient ring from the neon core through neon to dusk,
// broken at the top right where a sodium station sits, around a white
// centre -- and the product name in Monda, lower case. Colours come from
// the look and the pack's tokens.

import { useId } from "react";

import { useI18n } from "../../../../i18n/I18nProvider";

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  const gradient = useId();
  return (
    <span data-scope="wordmark" data-part="root" data-size={size} data-type="brand"
      className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-root"
    >
      <svg data-scope="wordmark" data-part="mark" viewBox="0 0 26 26" aria-hidden="true" focusable="false"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-mark"
      >
        <defs>
          <linearGradient id={gradient} x1="0" y1="0" x2="1" y2="1">
            <stop offset="0" style={{ stopColor: "var(--hub-accent-ink)" }} />
            <stop offset=".55" style={{ stopColor: "var(--hub-accent)" }} />
            <stop offset="1" style={{ stopColor: "var(--night-dusk)" }} />
          </linearGradient>
        </defs>
        <circle
          cx="13"
          cy="13"
          r="9.5"
          fill="none"
          stroke={`url(#${gradient})`}
          strokeWidth="3"
          strokeLinecap="round"
          strokeDasharray="48 11.7"
          transform="rotate(-58 13 13)"
        />
        <circle cx="13" cy="13" r="3.2" style={{ fill: "var(--hub-text-primary)" }} />
        <circle cx="21.3" cy="7.6" r="2.4" style={{ fill: "var(--hub-attention)" }} />
      </svg>
      <span data-scope="wordmark" data-part="word" lang="en"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-word"
      >
        {messages.common.appName}
      </span>
    </span>
  );
}
