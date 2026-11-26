import { useState } from "react";

import { expressionsStoreSticker } from "../../bridge/scopedExpressionsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { usePersonalStickers } from "./personalStickerStore";
import { StickerImage, type StickerSource } from "./StickerImage";

/**
 * Stores a received sticker's checked bytes as the person's own sticker, in
 * their default pack, keeping the title it arrived with.
 */
export async function addReceivedSticker(bytes: Uint8Array, title: string): Promise<string> {
  const stored = await expressionsStoreSticker(bytes);
  usePersonalStickers.getState().add({
    id: stored.stickerId,
    title,
    width: stored.width,
    height: stored.height,
    encodedBytes: stored.encodedBytes,
  });
  return stored.stickerId;
}

/**
 * The small sheet a tap on a received sticker opens: the sticker, its title,
 * and "Add to my stickers". `portal={false}` renders it in place (tests).
 */
export function StickerInfoDialog({
  open,
  onClose,
  source,
  title,
  portal,
}: {
  open: boolean;
  onClose(): void;
  source: StickerSource;
  title: string;
  portal?: boolean;
}) {
  const { locale, messages } = useI18n();
  const text = messages.expressions;
  const [adding, setAdding] = useState(false);
  const add = async () => {
    setAdding(true);
    try {
      await addReceivedSticker(source.bytes, title);
      toast.show({ tone: "positive", title: text.info.added, owner: "expressions" });
      onClose();
    } catch (error) {
      toast.show({ tone: "danger", title: commandErrorMessage(locale, commandErrorCode(error)), owner: "expressions" });
    } finally {
      setAdding(false);
    }
  };
  return (
    <HubDialog
      open={open}
      portal={portal}
      onClose={onClose}
      title={title === "" ? text.info.title : title}
      closeLabel={messages.common.close}
      size="sm"
      titleWrap
      footer={
        <HubButton type="button" variant="primary" disabled={adding} onClick={() => void add()}>
          {text.info.add}
        </HubButton>
      }
    >
      <div className="hub-sticker-info">
        <StickerImage source={source} alt={title} />
      </div>
    </HubDialog>
  );
}
