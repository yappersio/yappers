import { useState, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { StickerImage } from "./StickerImage";
import { StickerInfoDialog } from "./StickerInfoDialog";
import type { StickerBytesView } from "./useStickerBytes";
import "./expressions.css";

/** A sticker row's picture, loading tile or file card; a tap opens its info sheet. */
export function StickerFigure({
  view,
  title,
  fallback,
}: {
  view: StickerBytesView;
  title: string;
  fallback: ReactNode;
}) {
  const { messages } = useI18n();
  const [infoOpen, setInfoOpen] = useState(false);
  if (view.kind === "fallback") return <>{fallback}</>;
  if (view.kind === "loading") {
    return (
      <div
        data-scope="sticker-message"
        data-part="loading"
        className="hub-has-scope hub-scope-sticker-message hub-has-part hub-part-loading"
        aria-hidden="true"
      />
    );
  }
  return (
    <figure
      data-scope="sticker-message"
      data-part="root"
      className="hub-has-scope hub-scope-sticker-message hub-has-part hub-part-root"
    >
      <button
        type="button"
        className="hub-sticker-info-trigger"
        aria-haspopup="dialog"
        aria-label={title === "" ? messages.expressions.info.title : title}
        onClick={() => setInfoOpen(true)}
      >
        <StickerImage source={view.source} alt={title} />
      </button>
      {infoOpen && (
        <StickerInfoDialog open onClose={() => setInfoOpen(false)} source={view.source} title={title} />
      )}
    </figure>
  );
}
