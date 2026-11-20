import { useEffect, useState, type ReactNode } from "react";

import { directStickerBytes, type ConversationStickerSnapshot } from "../../bridge/backend";
import "../expressions/expressions.css";

/**
 * One DM sticker (review M4): its checked WebP at most 160 px, the title as
 * its alt text, and no file chrome. Bytes that do not load, or that the host
 * refuses because they do not hash to the sticker's id, show `fallback`, the
 * ordinary file card, never an empty row.
 */
export function DmStickerView({
  peerAccountId,
  deliveryId,
  sticker,
  fallback,
}: {
  peerAccountId: string;
  deliveryId: string;
  sticker: ConversationStickerSnapshot;
  fallback: ReactNode;
}) {
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let live = true;
    let created: string | null = null;
    directStickerBytes(peerAccountId, deliveryId)
      .then((bytes) => {
        if (!live) return;
        const copy = new ArrayBuffer(bytes.byteLength);
        new Uint8Array(copy).set(bytes);
        created = URL.createObjectURL(new Blob([copy], { type: "image/webp" }));
        setUrl(created);
      })
      .catch(() => {
        if (live) setFailed(true);
      });
    return () => {
      live = false;
      if (created !== null) URL.revokeObjectURL(created);
    };
  }, [peerAccountId, deliveryId]);

  if (failed) return <>{fallback}</>;
  if (url === null) {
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
      <img src={url} alt={sticker.title} draggable={false} />
    </figure>
  );
}
