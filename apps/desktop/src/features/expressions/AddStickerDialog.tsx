import { useEffect, useState } from "react";

import {
  expressionsDelete,
  expressionsImport,
  expressionsStickerBytes,
  type ExpressionsSticker,
} from "../../bridge/scopedExpressionsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { stickerTitle, usePersonalStickers, type PersonalPack } from "./personalStickerStore";
import { StickerImage, stickerSource, type StickerSource } from "./StickerImage";

const NEW_PACK = "new";

/** The emoji in `text`, as separate keywords (at most eight). */
export function emojiKeywords(text: string): string[] {
  const segments = [...new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(text)];
  return segments
    .map((segment) => segment.segment)
    .filter((segment) => /\p{Extended_Pictographic}/u.test(segment))
    .slice(0, 8);
}

/** A pack's shown name: the default pack's is localized. */
export function packTitle(pack: PersonalPack, defaultTitle: string): string {
  return pack.title === "" ? defaultTitle : pack.title;
}

/**
 * Saves an imported sticker into the pack the person chose, or a new pack
 * named `newPackName`, with its title and emoji keywords; answers the pack.
 */
export function saveAddedSticker(
  sticker: ExpressionsSticker,
  choice: { packId: string } | { newPackName: string },
  title: string,
  keywords: string[],
): string {
  const store = usePersonalStickers.getState();
  const packId = "packId" in choice ? choice.packId : store.createPack(choice.newPackName);
  usePersonalStickers.getState().add({
    id: sticker.stickerId,
    title: stickerTitle(title),
    width: sticker.width,
    height: sticker.height,
    encodedBytes: sticker.encodedBytes,
    keywords,
  }, packId);
  usePersonalStickers.getState().rename(sticker.stickerId, title);
  usePersonalStickers.getState().setKeywords(sticker.stickerId, keywords);
  return packId;
}

/**
 * Add sticker: pick a picture (the host fits it inside the 320 px square,
 * keeps its transparency and converts it into a sticker WebP within the
 * bounds), then name it, give it emoji and save it into a pack, or a new one.
 * Cancel deletes a converted file no pack holds.
 */
export function AddStickerDialog({
  open,
  onClose,
  initialPackId,
}: {
  open: boolean;
  onClose(): void;
  initialPackId?: string;
}) {
  const { locale, messages } = useI18n();
  const text = messages.expressions;
  const packs = usePersonalStickers((state) => state.document.packs);
  const [sticker, setSticker] = useState<ExpressionsSticker | null>(null);
  const [picture, setPicture] = useState<StickerSource | null>(null);
  const [title, setTitle] = useState("");
  const [keywords, setKeywords] = useState("");
  const [pack, setPack] = useState<string>(initialPackId ?? packs[0]?.id ?? NEW_PACK);
  const [newPackName, setNewPackName] = useState("");
  const [picking, setPicking] = useState(false);

  useEffect(() => {
    if (sticker === null) return undefined;
    let live = true;
    let created: string | null = null;
    void expressionsStickerBytes(sticker.stickerId).then((bytes) => {
      if (!live) return;
      const loaded = stickerSource(bytes);
      created = loaded.url;
      setPicture(loaded);
    }).catch(() => undefined);
    return () => {
      live = false;
      if (created !== null) URL.revokeObjectURL(created);
    };
  }, [sticker]);

  const reset = () => {
    setSticker(null);
    setPicture(null);
    setTitle("");
    setKeywords("");
    setNewPackName("");
  };
  const cancel = () => {
    const held = usePersonalStickers.getState().document.stickers.some((entry) => entry.id === sticker?.stickerId);
    if (sticker !== null && !held) void expressionsDelete(sticker.stickerId).catch(() => undefined);
    reset();
    onClose();
  };
  const pick = async () => {
    setPicking(true);
    try {
      const imported = await expressionsImport();
      if (imported !== null) setSticker(imported);
    } catch (error) {
      toast.show({ tone: "danger", title: commandErrorMessage(locale, commandErrorCode(error)), owner: "expressions" });
    } finally {
      setPicking(false);
    }
  };
  const save = () => {
    if (sticker === null) return;
    saveAddedSticker(
      sticker,
      pack === NEW_PACK ? { newPackName } : { packId: pack },
      title,
      emojiKeywords(keywords),
    );
    reset();
    onClose();
  };
  const options = [
    ...packs.map((entry) => ({ value: entry.id, label: packTitle(entry, text.packs.defaultTitle) })),
    { value: NEW_PACK, label: text.addFlow.newPack },
  ];
  return (
    <HubDialog
      open={open}
      onClose={cancel}
      title={text.addFlow.title}
      closeLabel={messages.common.close}
      size="sm"
      footer={
        <>
          <HubButton type="button" variant="secondary" onClick={cancel}>{text.addFlow.cancel}</HubButton>
          <HubButton
            type="button"
            variant="primary"
            disabled={sticker === null || (pack === NEW_PACK && newPackName.trim() === "")}
            onClick={save}
          >
            {text.addFlow.save}
          </HubButton>
        </>
      }
    >
      <div className="hub-sticker-add">
        <button type="button" className="hub-sticker-add-picture" disabled={picking} onClick={() => void pick()}>
          {picture === null ? <span>{text.addFlow.pick}</span> : <StickerImage source={picture} alt={title} />}
        </button>
        <HubTextField
          aria-label={text.addFlow.name}
          placeholder={text.addFlow.name}
          value={title}
          onChange={(event) => setTitle(stickerTitle(event.target.value))}
        />
        <HubTextField
          aria-label={text.addFlow.keywords}
          placeholder={text.addFlow.keywordsPlaceholder}
          value={keywords}
          onChange={(event) => setKeywords(event.target.value)}
        />
        <HubRadioGroup legend={text.addFlow.pack} options={options} value={pack} onValueChange={setPack} />
        {pack === NEW_PACK && (
          <HubTextField
            aria-label={text.addFlow.newPackName}
            placeholder={text.addFlow.newPackName}
            value={newPackName}
            onChange={(event) => setNewPackName(stickerTitle(event.target.value))}
          />
        )}
      </div>
    </HubDialog>
  );
}
