import { useEffect, useState } from "react";

import type { ConversationGifSnapshot } from "../../bridge/backend";
import type { ScopedMessageGif } from "../../bridge/scopedMessageDto";
import { useI18n } from "../../i18n/I18nProvider";
import { useConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { giphyAllowed, useExpressionSession } from "./expressionSessionStore";
import { GIPHY_ENABLED } from "./giphyConfig";
import { previewGiphyImage } from "./giphyPreview";
import { giphyMediaUrl } from "./giphyUrl";

export type GifCardContent = ConversationGifSnapshot | ScopedMessageGif;

/**
 * One received GIF: the animated rendition in normal mode, and in private
 * mode a placeholder that loads nothing until the reader chooses and shows
 * only the localized "GIF", never the sender's title (review M9). The title
 * is the image's plain-text alt, never a link or a caption that could become
 * one; the Space word filter masks or holds it like message text. While
 * GIPHY is hidden (`GIPHY_ENABLED`) every GIF shows as unavailable and
 * nothing is loaded.
 */
export function GifCard({
  gif,
  invalid = false,
  messageId,
}: {
  gif?: GifCardContent | null;
  invalid?: boolean;
  messageId: string;
}) {
  const { messages } = useI18n();
  const text = messages.expressions.gif;
  const { settings } = useConnectionPrivacy();
  const revealed = useExpressionSession((state) => state.revealed);
  const reveal = useExpressionSession((state) => state.reveal);
  const autoShow = useExpressionSession((state) => state.autoShowReceived);
  const setAutoShow = useExpressionSession((state) => state.setAutoShowReceived);
  const [reducedMotion, setReducedMotion] = useState(false);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    const query = window.matchMedia("(prefers-reduced-motion: reduce)");
    const update = () => setReducedMotion(query.matches);
    update();
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);
  if (!GIPHY_ENABLED || invalid || failed || gif === undefined || gif === null) {
    return (
      <div data-scope="gif-card" data-part="invalid" data-state="invalid"
        className="hub-has-scope hub-scope-gif-card hub-has-part hub-part-invalid">
        {text.invalid}
      </div>
    );
  }
  const allowed = giphyAllowed(settings);
  const shown = !allowed ? autoShow || revealed.has(messageId) : true;
  const still = reducedMotion;
  const source = giphyMediaUrl(still ? gif.stillUrl : gif.animatedUrl, still ? "still" : "animated");
  const ratio = gif.width > 0 && gif.height > 0 ? `${gif.width} / ${gif.height}` : "4 / 3";
  if (shown && source !== null) {
    return (
      <figure data-scope="gif-card" data-part="root" data-state="loaded"
        className="hub-has-scope hub-scope-gif-card hub-has-part hub-part-root">
        <img
          src={previewGiphyImage(source) ?? source}
          alt={gif.title}
          loading="lazy"
          decoding="async"
          referrerPolicy="no-referrer"
          draggable={false}
          style={{ aspectRatio: ratio }}
          onError={() => setFailed(true)}
        />
      </figure>
    );
  }
  return (
    <div data-scope="gif-card" data-part="placeholder" data-state="private"
      style={{ aspectRatio: ratio }}
      className="hub-has-scope hub-scope-gif-card hub-has-part hub-part-placeholder">
      <span data-type="caption">{text.title}</span>
      <HubButton
        type="button"
        variant="secondary"
        size="sm"
        onClick={() => reveal(messageId)}
      >
        {text.reveal}
      </HubButton>
      <HubCheckbox
        checked={autoShow}
        onCheckedChange={(checked) => {
          setAutoShow(checked);
          if (checked) reveal(messageId);
        }}
        label={text.alwaysShow}
      />
    </div>
  );
}
