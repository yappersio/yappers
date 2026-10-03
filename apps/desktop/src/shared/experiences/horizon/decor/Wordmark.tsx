// Horizon's wordmark (design-system 4.4 "Wordmark"; the mockup's `.brand`):
// a globe mark (the limb crossing it in atmosphere blue, the sun at its
// apex) and "Hub" in Monda.

import { useI18n } from "../../../../i18n/I18nProvider";

/** The mark's edge per size (the mockup's 22 px beside Monda 16). */
const MARK_PX = { sm: 18, md: 22, lg: 32 } as const;

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  const px = MARK_PX[size];
  return (
    <span data-scope="wordmark" data-part="root" data-size={size} data-type="brand"
      className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-root"
    >
      <svg
        data-scope="wordmark"
        data-part="mark"
        width={px}
        height={px}
        viewBox="0 0 24 24"
        aria-hidden="true"
        focusable="false"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-mark"
      >
        <circle data-part="globe" cx="12" cy="12" r="9.6"
          className="hub-has-part hub-part-globe"
        />
        <path data-part="limb" d="M2.9 14.6c5.6-3.5 12.6-3.5 18.2 0"
          className="hub-has-part hub-part-limb"
        />
        <circle data-part="sun" cx="12" cy="10.4" r="2.1"
          className="hub-has-part hub-part-sun"
        />
      </svg>
      <span data-scope="wordmark" data-part="name" lang="en"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-name"
      >
        {messages.common.appName}
      </span>
    </span>
  );
}
