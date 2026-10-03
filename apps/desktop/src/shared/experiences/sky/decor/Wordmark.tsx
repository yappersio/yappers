// Open Sky's wordmark (design-system 4.1 "Wordmark"; the mockup's `.home-btn`):
// the round home window, a house over the sky, which doubles as the Home link
// where the layout makes it one (the sky bar's glass circle is the skin's).
// The product name stays in the accessibility tree where the wordmark is not
// a link (the pre-product strip); a Home link names itself.

import { House } from "lucide-react";

import { useI18n } from "../../../../i18n/I18nProvider";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";

/** The house glyph per size (the mockup's 19 px in the 40 px home window). */
const GLYPH_PX = { sm: 16, md: 19, lg: 24 } as const;

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  return (
    <span data-scope="wordmark" data-part="root" data-size={size} className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-root">
      <House size={GLYPH_PX[size]} aria-hidden="true" data-scope="wordmark" data-part="glyph" className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-glyph" />
      <HubVisuallyHidden lang="en">{messages.common.appName}</HubVisuallyHidden>
    </span>
  );
}
