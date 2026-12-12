import { useEffect, useRef, useState } from "react";

import {
  expressionsDelete,
  expressionsStickerBytes,
  expressionsStoreSticker,
  type ExpressionsSticker,
  type StoredSticker,
} from "../../bridge/scopedExpressionsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { PhotoCropDialog } from "../../shared/ui/photo/PhotoCropDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import {
  packDisplayTitle,
  stickerTitle,
  usePersonalStickers,
} from "./personalStickerStore";
import { StickerImage, stickerSource, type StickerSource } from "./StickerImage";
import {
  STICKER_ACCEPT,
  STICKER_CROP_SPEC,
  STICKER_PICK_MAX_BYTES,
  pictureKind,
  rasterizeSvg,
} from "./stickerPicture";

import { EmojiPicker } from "../composer/EmojiPicker";

const NEW_PACK = "new";

export function StickerKeywords({ value, disabled, onChange }: {
  value: string;
  disabled?: boolean;
  onChange(value: string): void;
}) {
  const { messages } = useI18n();
  const text = messages.expressions.addFlow;
  const selected = emojiKeywords(value);
  return (
    <div role="group" aria-label={text.keywords}>
      <span data-type="caption">{text.keywords}</span>
      <EmojiPicker disabled={disabled || selected.length >= 8} onPick={(emoji) => {
        if (!selected.includes(emoji)) onChange(value + emoji);
      }} />
      {selected.map((emoji) => (
        <HubButton key={emoji} type="button" size="sm" variant="ghost" disabled={disabled}
          onClick={() => onChange(selected.filter((item) => item !== emoji).join(""))}>
          {emoji} ×
        </HubButton>
      ))}
      <div data-type="caption">{text.keywordsHint}</div>
    </div>
  );
}

/** The emoji in `text`, as separate keywords (at most eight). */
export function emojiKeywords(text: string): string[] {
  const segments = [...new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(text)];
  return segments
    .map((segment) => segment.segment)
    .filter((segment) => /\p{Extended_Pictographic}|\p{Regional_Indicator}{2}|\u20e3/u.test(segment))
    .slice(0, 8);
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
 * Ends a preview the dialog will not save: deletes a converted file it wrote, or hands a file
 * only received messages held back to them (`pending`), unless a personal pack already holds it.
 */
function discardPreview(sticker: StoredSticker | null): void {
  if (sticker === null || !(sticker.created || sticker.pending)) return;
  const held = usePersonalStickers.getState().document.stickers.some((entry) => entry.id === sticker.stickerId);
  if (!held) void expressionsDelete(sticker.stickerId).catch(() => undefined);
}

/**
 * Add sticker: pick a picture with the WebView's own file input (desktop and
 * phone alike); a still picture or an SVG is cropped square first
 * (`stickerPicture.ts`), an animation goes as it is. The host converts it into
 * a sticker WebP within the bounds. Then name it, give it emoji and save it
 * into a pack, or a new one. Cancel deletes a converted file no pack holds.
 */
export function AddStickerDialog({
  open,
  onClose,
  initialPackId,
  onBrowsePacks,
  portal = true,
}: {
  open: boolean;
  onClose(): void;
  initialPackId?: string;
  /** Opens the signed catalog from the picker's add flow, when the owner offers it. */
  onBrowsePacks?: () => void;
  /** Tests render the dialog inline; the product keeps the portal. */
  portal?: boolean;
}) {
  const { locale, messages } = useI18n();
  const text = messages.expressions;
  const packs = usePersonalStickers((state) => state.document.packs);
  const [sticker, setSticker] = useState<StoredSticker | null>(null);
  /** The bytes of the sticker previewed, stored again (confirmed) on Save. */
  const previewBytes = useRef<Uint8Array | null>(null);
  const [picture, setPicture] = useState<StickerSource | null>(null);
  const [title, setTitle] = useState("");
  const [keywords, setKeywords] = useState("");
  const [pack, setPack] = useState<string>(initialPackId ?? packs[0]?.id ?? NEW_PACK);
  const [newPackName, setNewPackName] = useState("");
  const [picking, setPicking] = useState(false);
  const [cropping, setCropping] = useState<File | null>(null);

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
      setPicture(null);
      if (created !== null) URL.revokeObjectURL(created);
    };
  }, [sticker]);

  useEffect(() => {
    if (sticker === null) return undefined;
    // Closing the dialog any way but Save ends the preview (the sticker folder is shared with
    // received, pack and Space stickers).
    return () => discardPreview(sticker);
  }, [sticker]);

  const reset = () => {
    setSticker(null);
    setPicture(null);
    setTitle("");
    setKeywords("");
    setNewPackName("");
  };
  const cancel = () => {
    discardPreview(sticker);
    reset();
    onClose();
  };
  const failed = (error: unknown) =>
    toast.show({ tone: "danger", title: commandErrorMessage(locale, commandErrorCode(error)), owner: "expressions" });
  const store = async (bytes: Uint8Array) => {
    const previous = sticker;
    const stored = await expressionsStoreSticker(bytes, { preview: true });
    if (previous !== null && previous.stickerId !== stored.stickerId) discardPreview(previous);
    previewBytes.current = bytes;
    setSticker(stored);
  };
  const pick = async (files: FileList) => {
    const file = files[0];
    if (file === undefined) return;
    if (file.size === 0 || file.size > STICKER_PICK_MAX_BYTES) {
      failed({ code: "sticker_too_large" });
      return;
    }
    setPicking(true);
    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      const kind = pictureKind(file.name, file.type, bytes);
      if (kind === "animated") await store(bytes);
      else setCropping(kind === "svg" ? await rasterizeSvg(bytes) : file);
    } catch (error) {
      failed(error);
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
    // Saved: a file only received messages held becomes the person's own.
    const bytes = previewBytes.current;
    if (sticker.pending && bytes !== null) void expressionsStoreSticker(bytes).catch(failed);
    reset();
    onClose();
  };
  const options = [
    ...packs.map((entry) => ({ value: entry.id, label: packDisplayTitle(entry, locale, text.packs.defaultTitle) })),
    { value: NEW_PACK, label: text.addFlow.newPack },
  ];
  return (
    <HubDialog
      open={open}
      onClose={cancel}
      title={text.addFlow.title}
      closeLabel={messages.common.close}
      size="sm"
      portal={portal}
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
        <div className="hub-sticker-add-picture">
          {picture === null ? null : <StickerImage source={picture} alt={title} />}
        </div>
        <HubFileTrigger
          label={text.addFlow.pick}
          accept={STICKER_ACCEPT}
          busy={picking}
          onFiles={(files) => void pick(files)}
        />
        <HubTextField
          aria-label={text.addFlow.name}
          placeholder={text.addFlow.name}
          value={title}
          onChange={(event) => setTitle(stickerTitle(event.target.value))}
        />
        <StickerKeywords value={keywords} onChange={setKeywords} />
        <HubRadioGroup legend={text.addFlow.pack} options={options} value={pack} onValueChange={setPack} />
        {onBrowsePacks !== undefined && (
          <HubButton type="button" variant="ghost" size="sm" onClick={onBrowsePacks}>
            {text.catalog.browse}
          </HubButton>
        )}
        {pack === NEW_PACK && (
          <HubTextField
            aria-label={text.addFlow.newPackName}
            placeholder={text.addFlow.newPackName}
            value={newPackName}
            onChange={(event) => setNewPackName(stickerTitle(event.target.value))}
          />
        )}
      </div>
      <PhotoCropDialog
        open={cropping !== null}
        file={cropping}
        title={text.addFlow.title}
        applyLabel={text.addFlow.save}
        spec={STICKER_CROP_SPEC}
        onApply={async (photo) => {
          try {
            await store(photo.bytes);
            setCropping(null);
            return { ok: true };
          } catch (error) {
            return { ok: false, message: commandErrorMessage(locale, commandErrorCode(error)) };
          }
        }}
        onFileChange={(file) => setCropping(file)}
        onClose={() => setCropping(null)}
      />
    </HubDialog>
  );
}
