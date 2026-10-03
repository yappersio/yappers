// Relay's wordmark (design-system 4.6 "Wordmark"; the mockup's `.tb-brand`):
// the lime slash mark and the product name in Bahnschrift 700 caps. The name
// is the product's ("Hub"), never the theme's. Functional: it doubles as the
// Home link where a layout says so, so the mark's colour stays in forced
// colours through `currentColor` on the text.

import { useI18n } from "../../../../i18n/I18nProvider";

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  return (
    <span data-scope="wordmark" data-part="root" data-size={size}
      className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-root"
    >
      <svg data-scope="wordmark" data-part="mark" viewBox="0 0 24 24" aria-hidden="true" focusable="false"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-mark"
      >
        <path d="M1 3h6l4.6 9L7 21H1l4.6-9z M23 3h-6l-4.6 9 4.6 9h6l-4.6-9z" />
      </svg>
      <span data-scope="wordmark" data-part="name" data-type="brand" lang="en"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-name"
      >
        {messages.common.appName}
      </span>
    </span>
  );
}
