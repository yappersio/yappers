import type { ReactNode } from "react";

import { scopedStickerBytes } from "../../bridge/scopedExpressionsBridge";
import type { ScopedMessageAttachment, ScopedMessageSticker } from "../../bridge/scopedMessageDto";
import { StickerFigure } from "../expressions/StickerFigure";
import { useStickerBytes } from "../expressions/useStickerBytes";

/**
 * One received Space sticker (design slice D8): its cleaned attachment
 * bytes at most 160 px, the title as its alt text, and no file chrome. A
 * sticker this device does not hold is fetched by the host first, without
 * anyone asking, while the row shows its loading tile. One whose bytes the
 * host refuses (not matching its id, review M1), one whose attachment is not
 * resolved yet or invalid, and one whose fetch failed until the file arrives,
 * show `fallback`, the ordinary attachment card, never an empty row.
 */
export function StickerMessageView({
  spaceId,
  channelId,
  createOperationId,
  attachment,
  sticker,
  fallback,
  sender = null,
  nameOf,
}: {
  spaceId: string;
  channelId: string;
  createOperationId: string;
  attachment: ScopedMessageAttachment;
  sticker: ScopedMessageSticker;
  fallback: ReactNode;
  /** Who sent it. */
  sender?: string | null;
  /** A member's name as this Space knows it. */
  nameOf?(accountId: string): string | undefined;
}) {
  const resolved = attachment.state !== "pending" && attachment.state !== "invalid";
  const view = useStickerBytes(
    `${spaceId}:${channelId}:${createOperationId}:${attachment.originOperationId}`,
    attachment.state === "available",
    () => scopedStickerBytes(spaceId, channelId, createOperationId),
    (code) => code === "expressions_unavailable",
    resolved,
  );
  if (!resolved) return <>{fallback}</>;
  return (
    <StickerFigure
      view={view}
      title={sticker.title}
      fallback={fallback}
      pack={sticker.pack ?? null}
      spaceId={spaceId}
      sender={sender}
      nameOf={nameOf}
    />
  );
}
