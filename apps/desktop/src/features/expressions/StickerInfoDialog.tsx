import { useRef, useState } from "react";

import type { StickerPackRef } from "../../bridge/backend";
import { expressionsStoreSticker, stickerPackCopy } from "../../bridge/scopedExpressionsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { stickerTitle, usePersonalStickers } from "./personalStickerStore";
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

/** "Add pack" on a received sticker's sheet, as it goes. */
export type PackCopyState =
  | { kind: "idle" }
  | { kind: "copying" }
  | { kind: "failed"; code: string };

export type PackCopyEvent = { kind: "start" } | { kind: "done" } | { kind: "failed"; code: string } | { kind: "cancel" };

/** The sheet's "Add pack" steps (pure): a cancel or a success returns to idle. */
export function packCopyStep(state: PackCopyState, event: PackCopyEvent): PackCopyState {
  switch (event.kind) {
    case "start":
      return state.kind === "copying" ? state : { kind: "copying" };
    case "failed":
      return state.kind === "copying" ? { kind: "failed", code: event.code } : state;
    case "done":
    case "cancel":
      return { kind: "idle" };
  }
}

/**
 * Copies the public pack `pack` names into a new pack of the person's own:
 * the host verifies the signed manifest and every sticker by hash.
 */
export async function addPublicPack(pack: StickerPackRef, spaceId: string | null): Promise<string> {
  const copied = await stickerPackCopy(pack, spaceId);
  const packId = usePersonalStickers.getState().createPack(copied.title);
  for (const { sticker, keywords } of copied.stickers) {
    usePersonalStickers.getState().add({
      id: sticker.stickerId,
      title: stickerTitle(sticker.title),
      width: sticker.width,
      height: sticker.height,
      encodedBytes: sticker.encodedBytes,
      keywords: [...new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(keywords)]
        .map((segment) => segment.segment),
    }, packId);
  }
  return packId;
}

/**
 * The small sheet a tap on a received sticker opens: the sticker, its title,
 * and "Add to my stickers"; for a sticker sent from a public pack also the
 * pack and "Add pack", with progress and Cancel. `portal={false}` renders it
 * in place (tests); `initialCopy` is a test seam.
 */
export function StickerInfoDialog({
  open,
  onClose,
  source,
  title,
  pack = null,
  spaceId = null,
  portal,
  initialCopy,
}: {
  open: boolean;
  onClose(): void;
  source: StickerSource;
  title: string;
  pack?: StickerPackRef | null;
  spaceId?: string | null;
  portal?: boolean;
  initialCopy?: PackCopyState;
}) {
  const { locale, messages } = useI18n();
  const text = messages.expressions;
  const [adding, setAdding] = useState(false);
  const [copy, setCopy] = useState<PackCopyState>(initialCopy ?? { kind: "idle" });
  const attempt = useRef(0);
  const dispatch = (event: PackCopyEvent) => setCopy((current) => packCopyStep(current, event));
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
  const addPack = (reference: StickerPackRef) => {
    const current = ++attempt.current;
    dispatch({ kind: "start" });
    addPublicPack(reference, spaceId)
      .then(() => {
        if (current !== attempt.current) return;
        dispatch({ kind: "done" });
        toast.show({ tone: "positive", title: text.info.packAdded, owner: "expressions" });
        onClose();
      })
      .catch((error: unknown) => {
        if (current === attempt.current) dispatch({ kind: "failed", code: commandErrorCode(error) });
      });
  };
  const cancelCopy = () => {
    attempt.current += 1;
    dispatch({ kind: "cancel" });
  };
  return (
    <HubDialog
      open={open}
      portal={portal}
      onClose={() => {
        cancelCopy();
        onClose();
      }}
      title={title === "" ? text.info.title : title}
      closeLabel={messages.common.close}
      size="sm"
      titleWrap
      busy={copy.kind === "copying"}
      footer={
        <>
          {pack !== null && (copy.kind === "copying" ? (
            <HubButton type="button" variant="secondary" onClick={cancelCopy}>{text.importLink.cancel}</HubButton>
          ) : (
            <HubButton type="button" variant="secondary" onClick={() => addPack(pack)}>{text.info.addPack}</HubButton>
          ))}
          <HubButton type="button" variant="primary" disabled={adding} onClick={() => void add()}>
            {text.info.add}
          </HubButton>
        </>
      }
    >
      <div className="hub-sticker-info">
        <StickerImage source={source} alt={title} />
        {pack !== null && <p className="hub-sticker-import-note">{text.info.fromPack}</p>}
        {copy.kind === "copying" && <HubProgress label={text.info.addingPack} valueText={text.info.addingPack} />}
        {copy.kind === "failed" && (
          <p role="alert" className="hub-sticker-import-error">{commandErrorMessage(locale, copy.code)}</p>
        )}
      </div>
    </HubDialog>
  );
}
