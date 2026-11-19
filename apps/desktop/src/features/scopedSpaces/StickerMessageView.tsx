import { useEffect, useState } from "react";

import { previewScopedAttachment } from "../../bridge/scopedAttachmentsBridge";
import type { ScopedMessageAttachment, ScopedMessageSticker } from "../../bridge/scopedMessageDto";

/**
 * One received Space sticker (design slice D8): its cleaned attachment
 * bytes at most 160 px, the title as its alt text, and no file chrome. A
 * sticker this device has not downloaded, or one whose bytes do not load,
 * falls back to its ordinary attachment card (the caller keeps that view).
 */
export function StickerMessageView({
  spaceId,
  channelId,
  createOperationId,
  attachment,
  sticker,
}: {
  spaceId: string;
  channelId: string;
  createOperationId: string;
  attachment: ScopedMessageAttachment;
  sticker: ScopedMessageSticker;
}) {
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const available = attachment.state === "available";

  useEffect(() => {
    if (!available) return undefined;
    let live = true;
    let created: string | null = null;
    previewScopedAttachment(spaceId, channelId, createOperationId, attachment.originOperationId)
      .then((buffer) => {
        if (!live) return;
        created = URL.createObjectURL(new Blob([buffer], { type: "image/webp" }));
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

  if (!available || failed) return null;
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
