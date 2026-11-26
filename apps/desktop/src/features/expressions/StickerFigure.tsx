import type { ReactNode } from "react";

import { StickerImage } from "./StickerImage";
import type { StickerBytesView } from "./useStickerBytes";
import "./expressions.css";

/** A sticker row's picture, loading tile or file card. */
export function StickerFigure({
  view,
  title,
  fallback,
}: {
  view: StickerBytesView;
  title: string;
  fallback: ReactNode;
}) {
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
      <StickerImage source={view.source} alt={title} />
    </figure>
  );
}
