// Open Sky's wordmark (design-system 4.1 "Wordmark"; the mockup's `.home-btn`):
// the round home window, now holding the shared bird, which doubles as the Home
// link where the layout makes it one (the skin draws its glass on hover and focus).
// The product name stays in the accessibility tree where the wordmark is not
// a link (the pre-product strip); a Home link names itself.

import { useI18n } from "../../../../i18n/I18nProvider";
import { BrandBird } from "../../../ui/brand/BrandBird";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";

/** The bird per size inside the 40 px home window. */
const GLYPH_PX = { sm: 20, md: 26, lg: 36 } as const;

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  return (
    <span data-scope="wordmark" data-part="root" data-size={size} className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-root">
      <BrandBird size={GLYPH_PX[size]} />
      <HubVisuallyHidden lang="en">{messages.common.appName}</HubVisuallyHidden>
    </span>
  );
}
