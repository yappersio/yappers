import type { ReactNode } from "react";

import { directStickerBytes, type ConversationStickerSnapshot } from "../../bridge/backend";
import { StickerFigure } from "../expressions/StickerFigure";
import { useStickerBytes } from "../expressions/useStickerBytes";

/** The host's refusals of a DM sticker's bytes: no fetch or wait changes them. */
export const DM_STICKER_REFUSALS: ReadonlySet<string> = new Set([
  "dm_attachment_corrupt",
  "dm_attachment_preview_too_large",
  "dm_attachment_not_found",
  "dm_attachment_invalid_input",
]);

/**
 * One DM sticker (review M4): its checked WebP at most 160 px, the title as
 * its alt text, and no file chrome. A received sticker this device does not
 * hold is fetched by the host first, without anyone asking, while the row
 * shows its loading tile. Bytes the host refuses because they do not hash to
 * the sticker's id show `fallback`, the ordinary file card; so does a fetch
 * that failed, until the file arrives (`held`).
 */
export function DmStickerView({
  peerAccountId,
  deliveryId,
  held,
  sticker,
  fallback,
  sender = null,
  nameOf,
}: {
  peerAccountId: string;
  deliveryId: string;
  /** Whether this device holds the sticker's file. */
  held: boolean;
  sticker: ConversationStickerSnapshot;
  fallback: ReactNode;
  /** Who sent it: the peer or this account. */
  sender?: string | null;
  /** Names this app knows: the peer's and this account's own. */
  nameOf?(accountId: string): string | undefined;
}) {
  const view = useStickerBytes(
    `${peerAccountId}:${deliveryId}`,
    held,
    () => directStickerBytes(peerAccountId, deliveryId),
    (code) => DM_STICKER_REFUSALS.has(code),
  );
  return (
    <StickerFigure
      view={view}
      title={sticker.title}
      fallback={fallback}
      pack={sticker.pack ?? null}
      sender={sender}
      nameOf={nameOf}
    />
  );
}
