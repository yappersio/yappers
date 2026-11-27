import { useState, type ReactNode } from "react";

import type { StickerPackRef } from "../../bridge/backend";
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
  pack = null,
  spaceId = null,
}: {
  view: StickerBytesView;
  title: string;
  fallback: ReactNode;
  /** The public pack the sender attached, which the info sheet offers to add. */
  pack?: StickerPackRef | null;
  /** The Space the sticker came from, whose governance knows the pack author's devices. */
  spaceId?: string | null;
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
        <StickerInfoDialog
          open
          onClose={() => setInfoOpen(false)}
          source={view.source}
          title={title}
          pack={pack}
          spaceId={spaceId}
        />
      )}
    </figure>
  );
}
