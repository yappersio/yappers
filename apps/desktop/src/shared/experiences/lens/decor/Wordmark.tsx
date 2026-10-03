// Aperture's wordmark (design-system 4.3 "Wordmark"; the mockup's `.mark`):
// the metal aperture mark, a brushed metal ring around graphite glass with
// the six-blade aperture glyph. The product name ("Hub", never the theme's)
// stays in the accessibility tree; where the wordmark is the Home link, the
// link names itself.

import { Aperture } from "lucide-react";

import { useI18n } from "../../../../i18n/I18nProvider";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";

/** The glyph per size (the mockup's 14 px in the 26 px mark). */
const GLYPH_PX = { sm: 12, md: 14, lg: 22 } as const;

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  return (
    <span data-scope="wordmark" data-part="root" data-size={size}
      className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-root"
    >
      <span data-scope="wordmark" data-part="mark" aria-hidden="true"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-mark"
      >
        <span data-scope="wordmark" data-part="glass"
          className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-glass"
        >
          <Aperture size={GLYPH_PX[size]} focusable={false} />
        </span>
      </span>
      <HubVisuallyHidden lang="en">{messages.common.appName}</HubVisuallyHidden>
    </span>
  );
}
