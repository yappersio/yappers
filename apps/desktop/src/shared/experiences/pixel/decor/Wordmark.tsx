// Pixel City's wordmark (design-system 4.5 "Wordmark"; the mockup's
// `.lm.home`): the home dome sprite, the vantage point of both artworks,
// standing on the horizon with its "HOME" sign under it where the skyline
// makes it the Home link (the sign is the skin's to show; a Home link names
// itself). The product name stays in the accessibility tree where the
// wordmark is not a link (the pre-product strip).

import { useI18n } from "../../../../i18n/I18nProvider";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";
import { HOME_DOME } from "../art/sprites";
import { PixelSprite } from "./PixelSprite";

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  return (
    <span data-scope="wordmark" data-part="root" data-size={size}
      className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-root"
    >
      <span data-scope="wordmark" data-part="mark" aria-hidden="true"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-mark"
      >
        <PixelSprite sprite={HOME_DOME} unit={size === "lg" ? 2 : 1} />
      </span>
      <span data-scope="wordmark" data-part="sign" aria-hidden="true"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-sign"
      >
        {messages.shell.routes.home}
      </span>
      <HubVisuallyHidden lang="en">{messages.common.appName}</HubVisuallyHidden>
    </span>
  );
}
