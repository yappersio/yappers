import { Plus } from "lucide-react";
import { useEffect, useState } from "react";

import {
  scopedExpressionsAdd,
  scopedExpressionsList,
  scopedExpressionsRemove,
  type ScopedExpressionsList,
  type ScopedStickerPackItem,
} from "../../bridge/scopedExpressionsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { StickerImage } from "../expressions/StickerImage";
import { useStickerSource, type TileSource } from "../expressions/StickerTab";
import { usePersonalStickers, type PersonalSticker } from "../expressions/personalStickerStore";
import "../expressions/expressions.css";

function Thumb({ source, title }: { source: TileSource; title: string }) {
  const { picture, sentinel } = useStickerSource(source);
  return (
    <>
      <span ref={sentinel} aria-hidden="true" />
      {picture === null ? null : <StickerImage source={picture} alt={title} />}
    </>
  );
}

/**
 * Space settings → Expressions: the Space's sticker pack, where the
 * `manage_expressions` permission lives (design slice D8). A holder removes
 * items (through the danger confirmation) and adds stickers from their own;
 * adding the first one enables the pack's channel, which also needs
 * `manage_channels`. `initialPack` is a test seam.
 */
export function ScopedStickerPackSettings({
  spaceId,
  canManageExpressions,
  canManageChannels,
  initialPack,
}: {
  spaceId: string;
  canManageExpressions: boolean;
  canManageChannels: boolean;
  initialPack?: ScopedExpressionsList;
}) {
  const { locale, messages } = useI18n();
  const text = messages.expressions;
  const confirm = useConfirm();
  const personal = usePersonalStickers((state) => state.document.stickers);
  const [pack, setPack] = useState<ScopedExpressionsList | null>(initialPack ?? null);
  const [version, setVersion] = useState(0);
  const [adding, setAdding] = useState(false);

  useEffect(() => {
    if (initialPack !== undefined) return undefined;
    let live = true;
    scopedExpressionsList(spaceId)
      .then((value) => {
        if (live) setPack(value);
      })
      .catch(() => {
        if (live) setPack({ enabled: false, maxItems: 0, items: [] });
      });
    return () => {
      live = false;
    };
  }, [spaceId, version, initialPack]);

  const failed = (error: unknown) =>
    toast.show({ tone: "danger", title: commandErrorMessage(locale, commandErrorCode(error)), owner: "expressions" });
  const add = async (sticker: PersonalSticker) => {
    try {
      await scopedExpressionsAdd(spaceId, sticker.id, sticker.title);
      setVersion((value) => value + 1);
    } catch (error) {
      failed(error);
    }
  };
  const remove = async (item: ScopedStickerPackItem) => {
    try {
      await scopedExpressionsRemove(spaceId, item.createOperationId);
      setVersion((value) => value + 1);
    } catch (error) {
      failed(error);
    }
  };
  if (pack === null) return null;
  const canAdd = canManageExpressions && (pack.enabled || canManageChannels)
    && (pack.maxItems === 0 || pack.items.length < pack.maxItems);
  return (
    <div className="hub-sticker-space-pack">
      <h3 data-type="caption" className="hub-expression-sticker-heading">
        {text.sticker.space.pack}
        {pack.enabled && pack.maxItems > 0 ? ` · ${pack.items.length} / ${pack.maxItems}` : ""}
      </h3>
      {!pack.enabled && <p className="hub-expression-sticker-note">{text.sticker.space.notEnabled}</p>}
      {pack.enabled && pack.items.length === 0 && (
        <p className="hub-expression-sticker-note">{text.sticker.noSpaceStickers}</p>
      )}
      <div className="hub-expression-sticker-grid">
        {pack.items.map((item) => (
          <div key={item.createOperationId} className="hub-expression-sticker-tile">
            <div className="hub-expression-sticker-pick">
              <Thumb source={{ kind: "space", spaceId, packItem: item.createOperationId }} title={item.title} />
            </div>
            {canManageExpressions && (
              <button
                type="button"
                className="hub-expression-sticker-remove"
                aria-label={`${text.sticker.space.remove}: ${item.title}`}
                onClick={() => {
                  void confirm({
                    title: text.sticker.space.removeConfirm,
                    description: `${text.sticker.space.remove}: ${item.title}`,
                    confirmLabel: text.sticker.space.remove,
                    tone: "danger",
                  }).then((answer) => {
                    if (answer.status === "confirmed") void remove(item);
                  });
                }}
              >
                ×
              </button>
            )}
          </div>
        ))}
        {canAdd && personal.length > 0 && (
          <button
            type="button"
            className="hub-expression-sticker-pick"
            aria-label={pack.enabled ? text.sticker.space.addToPack : text.sticker.space.enable}
            aria-expanded={adding}
            onClick={() => setAdding((value) => !value)}
          >
            <Plus aria-hidden="true" />
          </button>
        )}
      </div>
      {canAdd && adding && (
        <>
          <h3 data-type="caption" className="hub-expression-sticker-heading">{text.sticker.mine}</h3>
          <div className="hub-expression-sticker-grid">
            {personal.map((sticker) => (
              <button
                key={sticker.id}
                type="button"
                className="hub-expression-sticker-pick"
                aria-label={`${text.sticker.space.addToPack}: ${sticker.title === "" ? text.sticker.replyExcerpt : sticker.title}`}
                onClick={() => void add(sticker)}
              >
                <Thumb source={{ kind: "personal", stickerId: sticker.id }} title={sticker.title} />
              </button>
            ))}
          </div>
        </>
      )}
      {!canManageExpressions && <p className="hub-expression-sticker-note">{text.sticker.space.permission}</p>}
    </div>
  );
}
