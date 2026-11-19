import { useEffect, useState, type ReactNode } from "react";

import { scopedStickerBytes } from "../../bridge/scopedExpressionsBridge";
import type { ScopedMessageAttachment, ScopedMessageSticker } from "../../bridge/scopedMessageDto";

/**
 * One received Space sticker (design slice D8): its cleaned attachment
 * bytes at most 160 px, the title as its alt text, and no file chrome. A
 * sticker this device has not downloaded is the caller's attachment card;
 * one whose bytes do not load or do not match its id shows `fallback`, the
 * same card, never an empty row (review M1).
 */
export function StickerMessageView({
  spaceId,
  channelId,
  createOperationId,
  attachment,
  sticker,
  fallback,
}: {
  spaceId: string;
  channelId: string;
  createOperationId: string;
  attachment: ScopedMessageAttachment;
  sticker: ScopedMessageSticker;
  fallback: ReactNode;
}) {
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const available = attachment.state === "available";

  useEffect(() => {
    if (!available) return undefined;
    let live = true;
    let created: string | null = null;
    scopedStickerBytes(spaceId, channelId, createOperationId)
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
  }, [available, spaceId, channelId, createOperationId, attachment.originOperationId]);

  if (!available || failed) return <>{fallback}</>;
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
