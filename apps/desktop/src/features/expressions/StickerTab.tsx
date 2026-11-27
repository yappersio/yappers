import { Link2, Plus, Settings2, Star } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import {
  expressionsStickerBytes,
  scopedExpressionsAdd,
  scopedExpressionsItemBytes,
  scopedExpressionsList,
  scopedExpressionsRemove,
  type ScopedExpressionsList,
  type ScopedStickerPackItem,
} from "../../bridge/scopedExpressionsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { AddStickerDialog, packTitle } from "./AddStickerDialog";
import { ImportPackDialog } from "./ImportPackDialog";
import {
  packStickers,
  spaceStickerKey,
  usePersonalStickers,
  type PersonalSticker,
} from "./personalStickerStore";
import {
  BUILTIN_STICKER_PACKS,
  builtinStickerBytes,
  builtinStickerId,
  builtinStickerKey,
  type BuiltinSticker,
} from "./builtinStickerPacks";
import { StickerImage, stickerSource, type StickerSource } from "./StickerImage";

/** One sticker the composer picked. */
export type PickedSticker =
  /** `packId`: the public pack it was picked from, whose reference the host attaches. */
  | { kind: "personal"; stickerId: string; title: string; packId?: string }
  | { kind: "space"; packItem: string; title: string };

export interface StickerSpaceContext {
  spaceId: string;
  canManageExpressions: boolean;
  canManageChannels: boolean;
}

/** Where a picker tile's bytes come from. */
type TileSource =
  | { kind: "personal"; stickerId: string }
  | { kind: "space"; spaceId: string; packItem: string }
  | { kind: "builtin"; sticker: BuiltinSticker };

/**
 * The Stickers tab (design slice D8): the packs bundled with the app first,
 * then the personal pack and the Space's pack, each tile a button that sends
 * the sticker as its own message (a built-in sticker sends as a personal
 * one, see `builtinStickerPacks.ts`). The manager dialog adds, deletes, favourites and manages the
 * Space pack. A Space with no expressions channel says so; a manager with
 * both bits enables it by adding the first sticker.
 */
export function StickerTab({
  space,
  onPick,
}: {
  space?: StickerSpaceContext;
  onPick?(sticker: PickedSticker): void | Promise<void>;
}) {
  const { locale, messages } = useI18n();
  const text = messages.expressions;
  const document = usePersonalStickers((state) => state.document);
  const remove = usePersonalStickers((state) => state.remove);
  const rename = usePersonalStickers((state) => state.rename);
  const toggleFavourite = usePersonalStickers((state) => state.toggleFavourite);
  const [query, setQuery] = useState("");
  const [pack, setPack] = useState<ScopedExpressionsList | null>(null);
  const [packVersion, setPackVersion] = useState(0);
  const [managerOpen, setManagerOpen] = useState(false);
  const [adding, setAdding] = useState(false);
  const [importingPack, setImportingPack] = useState(false);

  useEffect(() => {
    usePersonalStickers.getState().reload();
  }, []);

  // Review M5: keyed by the Space id, never the context object a composer
  // recreates on every render, so the pack is listed once per open or change.
  const spaceId = space?.spaceId;
  useEffect(() => {
    if (spaceId === undefined) {
      setPack(null);
      return;
    }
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
  }, [spaceId, packVersion]);

  const search = query.trim().toLocaleLowerCase(locale);
  const matches = (title: string, emoji: readonly string[]) =>
    search === ""
    || title.toLocaleLowerCase(locale).includes(search)
    || emoji.some((keyword) => keyword.includes(query.trim()));
  const personalPacks = document.packs
    .map((entry) => ({
      pack: entry,
      stickers: packStickers(document, entry).filter((sticker) => matches(sticker.title, sticker.keywords)),
    }))
    .filter((entry) => entry.stickers.length > 0);
  const personalCount = personalPacks.reduce((sum, entry) => sum + entry.stickers.length, 0);
  const spaceItems = (pack?.items ?? []).filter((item) =>
    item.title.toLocaleLowerCase(locale).includes(search),
  );
  const builtinPacks = BUILTIN_STICKER_PACKS.map((builtin) => ({
    pack: builtin,
    stickers: builtin.stickers.filter((sticker) => matches(sticker.title, sticker.emoji)),
  })).filter((entry) => entry.stickers.length > 0);
  const close = () => setManagerOpen(false);

  const pickBuiltin = async (sticker: BuiltinSticker) => {
    try {
      const stickerId = await builtinStickerId(sticker);
      await onPick?.({ kind: "personal", stickerId, title: sticker.title });
    } catch (error) {
      toast.show({
        tone: "danger",
        title: commandErrorMessage(locale, commandErrorCode(error)),
        owner: "expressions",
      });
    }
  };

  const addToSpace = async (sticker: PersonalSticker) => {
    if (space === undefined) return;
    try {
      await scopedExpressionsAdd(space.spaceId, sticker.id, sticker.title);
      setPackVersion((value) => value + 1);
    } catch (error) {
      toast.show({
        tone: "danger",
        title: commandErrorMessage(locale, commandErrorCode(error)),
        owner: "expressions",
      });
    }
  };

  const removeFromSpace = async (item: ScopedStickerPackItem) => {
    if (space === undefined) return;
    try {
      await scopedExpressionsRemove(space.spaceId, item.createOperationId);
      setPackVersion((value) => value + 1);
    } catch (error) {
      toast.show({
        tone: "danger",
        title: commandErrorMessage(locale, commandErrorCode(error)),
        owner: "expressions",
      });
    }
  };

  return (
    <div
      data-scope="expression-picker"
      data-part="sticker"
      className="hub-has-scope hub-scope-expression-picker hub-has-part hub-part-sticker"
    >
      <HubSearchField
        value={query}
        onValueChange={setQuery}
        clearLabel={messages.composer.emojiClearSearch}
        label={text.sticker.search}
        placeholder={text.sticker.search}
      />
      <div className="hub-expression-sticker-actions">
        <HubButton type="button" variant="secondary" size="sm" onClick={() => setAdding(true)}>
          <Plus aria-hidden="true" size={14} /> {text.sticker.add}
        </HubButton>
        <HubButton type="button" variant="ghost" size="sm" onClick={() => setImportingPack(true)}>
          <Link2 aria-hidden="true" size={14} /> {text.importLink.open}
        </HubButton>
        <HubButton type="button" variant="ghost" size="sm" onClick={() => setManagerOpen(true)}>
          <Settings2 aria-hidden="true" size={14} /> {text.sticker.manage}
        </HubButton>
      </div>
      <div className="hub-expression-sticker-list">
        {builtinPacks.map(({ pack: builtin, stickers }) => (
          <section key={builtin.id} className="hub-expression-sticker-section">
            <h3 data-type="caption" className="hub-expression-sticker-heading">{builtin.title[locale]}</h3>
            <div
              role="grid"
              aria-label={builtin.title[locale]}
              aria-rowcount={Math.ceil(stickers.length / 4)}
              aria-colcount={4}
              className="hub-expression-sticker-grid"
            >
              {stickers.map((sticker) => (
                <StickerTile
                  key={builtinStickerKey(sticker)}
                  title={sticker.title}
                  source={{ kind: "builtin", sticker }}
                  onPick={() => void pickBuiltin(sticker)}
                />
              ))}
            </div>
          </section>
        ))}
        {personalPacks.map(({ pack: own, stickers }) => (
          <section key={own.id} className="hub-expression-sticker-section">
            <h3 data-type="caption" className="hub-expression-sticker-heading">
              {packTitle(own, text.packs.defaultTitle)}
            </h3>
            <div
              role="grid"
              aria-label={packTitle(own, text.packs.defaultTitle)}
              aria-rowcount={Math.ceil(stickers.length / 4)}
              aria-colcount={4}
              className="hub-expression-sticker-grid"
            >
              {stickers.map((sticker) => (
                <StickerTile
                  key={sticker.id}
                  title={sticker.title}
                  source={{ kind: "personal", stickerId: sticker.id }}
                  favourite={document.favourites.includes(sticker.id)}
                  onFavourite={() => toggleFavourite(sticker.id)}
                  onPick={() =>
                    void onPick?.({
                      kind: "personal",
                      stickerId: sticker.id,
                      title: sticker.title,
                      ...(own.public ? { packId: own.id } : {}),
                    })
                  }
                />
              ))}
            </div>
          </section>
        ))}
        {spaceItems.length > 0 && (builtinPacks.length > 0 || personalCount > 0) && (
          <h3 data-type="caption" className="hub-expression-sticker-heading">{text.sticker.space.pack}</h3>
        )}
        {(spaceItems.length > 0 || (builtinPacks.length === 0 && personalCount === 0)) && (
          <div
            data-part="sticker-grid"
            role="grid"
            aria-label={text.tabs.stickers}
            aria-rowcount={Math.max(1, Math.ceil(spaceItems.length / 4))}
            aria-colcount={4}
            className="hub-expression-sticker-grid"
          >
            {space === undefined
              ? null
              : spaceItems.map((item) => (
                  <StickerTile
                    key={item.createOperationId}
                    title={item.title}
                    source={{ kind: "space", spaceId: space.spaceId, packItem: item.createOperationId }}
                    favourite={document.favourites.includes(
                      spaceStickerKey(space.spaceId, item.messageId),
                    )}
                    onFavourite={() =>
                      toggleFavourite(spaceStickerKey(space.spaceId, item.messageId))
                    }
                    onPick={() =>
                      void onPick?.({
                        kind: "space",
                        packItem: item.createOperationId,
                        title: item.title,
                      })
                    }
                  />
                ))}
          </div>
        )}
      </div>
      {personalCount === 0 && spaceItems.length === 0 && builtinPacks.length === 0 && (
        <p className="hub-expression-sticker-note">{text.sticker.none}</p>
      )}
      {space !== undefined && pack !== null && !pack.enabled && (
        <p className="hub-expression-sticker-note">{text.sticker.space.notEnabled}</p>
      )}
      {adding && <AddStickerDialog open onClose={() => setAdding(false)} />}
      {importingPack && <ImportPackDialog open onClose={() => setImportingPack(false)} />}
      <StickerManagerDialog
        open={managerOpen}
        onClose={close}
        personal={document.stickers}
        favourites={document.favourites}
        space={space}
        pack={pack}
        onImport={() => setAdding(true)}
        onDelete={remove}
        onRename={rename}
        onFavourite={toggleFavourite}
        onAddToSpace={(sticker) => void addToSpace(sticker)}
        onRemoveFromSpace={(item) => void removeFromSpace(item)}
      />
    </div>
  );
}

function StickerTile({
  title,
  source,
  favourite,
  onFavourite,
  onPick,
}: {
  title: string;
  source: TileSource;
  /** Omitted for a built-in sticker, which has no favourite. */
  favourite?: boolean;
  onFavourite?(): void;
  onPick(): void;
}) {
  const { messages } = useI18n();
  const text = messages.expressions;
  const picture = useStickerSource(source);
  return (
    <div className="hub-expression-sticker-tile">
      <button
        type="button"
        role="gridcell"
        aria-label={`${title === "" ? text.sticker.replyExcerpt : title}, ${text.sticker.replyExcerpt}`}
        className="hub-expression-sticker-pick"
        onClick={onPick}
        disabled={picture === null}
      >
        {picture === null ? (
          <span className="hub-expression-sticker-broken">{text.sticker.replyExcerpt}</span>
        ) : (
          <StickerImage source={picture} alt="" />
        )}
      </button>
      {favourite !== undefined && onFavourite !== undefined && (
        <button
          type="button"
          className="hub-expression-sticker-star"
          aria-label={favourite ? text.sticker.unfavourite : text.sticker.favourite}
          aria-pressed={favourite}
          onClick={onFavourite}
        >
          <Star aria-hidden="true" size={12} fill={favourite ? "currentColor" : "none"} />
        </button>
      )}
    </div>
  );
}

function useStickerSource(source: TileSource): StickerSource | null {
  const [picture, setPicture] = useState<StickerSource | null>(null);
  const key =
    source.kind === "personal"
      ? `personal:${source.stickerId}`
      : source.kind === "space"
        ? `space:${source.spaceId}:${source.packItem}`
        : builtinStickerKey(source.sticker);
  useEffect(() => {
    let live = true;
    let created: string | null = null;
    const read =
      source.kind === "personal"
        ? expressionsStickerBytes(source.stickerId)
        : source.kind === "space"
          ? scopedExpressionsItemBytes(source.spaceId, source.packItem)
          : builtinStickerBytes(source.sticker);
    read
      .then((bytes) => {
        if (!live) return;
        const loaded = stickerSource(bytes);
        created = loaded.url;
        setPicture(loaded);
      })
      .catch(() => {
        if (live) setPicture(null);
      });
    return () => {
      live = false;
      if (created !== null) URL.revokeObjectURL(created);
    };
    // The key names the exact bytes; the source object itself is recreated per render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  return picture;
}

/** The Manage stickers dialog; `portal={false}` renders it in place (tests). */
export function StickerManagerDialog({
  open,
  portal,
  onClose,
  personal,
  favourites,
  space,
  pack,
  onImport,
  onDelete,
  onRename,
  onFavourite,
  onAddToSpace,
  onRemoveFromSpace,
}: {
  open: boolean;
  portal?: boolean;
  onClose(): void;
  personal: readonly PersonalSticker[];
  favourites: readonly string[];
  space?: StickerSpaceContext;
  pack: ScopedExpressionsList | null;
  onImport(): void;
  onDelete(id: string): void;
  onRename(id: string, title: string): void;
  onFavourite(key: string): void;
  onAddToSpace(sticker: PersonalSticker): void;
  onRemoveFromSpace(item: ScopedStickerPackItem): void;
}) {
  const { messages } = useI18n();
  const text = messages.expressions;
  const confirm = useConfirm();
  const favouriteStickers = useMemo(
    () => personal.filter((sticker) => favourites.includes(sticker.id)),
    [personal, favourites],
  );
  const packItems = pack?.items ?? [];
  const favouritePackItems = useMemo(
    () =>
      space === undefined
        ? []
        : packItems.filter((item) =>
            favourites.includes(spaceStickerKey(space.spaceId, item.messageId)),
          ),
    [favourites, packItems, space],
  );
  return (
    <HubDialog
      open={open}
      portal={portal}
      onClose={onClose}
      title={text.sticker.manage}
      closeLabel={messages.common.close}
      size="md"
      footer={
        <HubButton type="button" variant="secondary" onClick={onClose}>
          {messages.common.close}
        </HubButton>
      }
    >
      <div className="hub-expression-sticker-manager">
        <section>
          <h3>{text.sticker.mine}</h3>
          <div className="hub-expression-sticker-grid">
            {personal.map((sticker) => (
              <div key={sticker.id} className="hub-expression-sticker-entry">
                <div className="hub-expression-sticker-tile">
                  <StickerTile
                    title={sticker.title}
                    source={{ kind: "personal", stickerId: sticker.id }}
                    favourite={favourites.includes(sticker.id)}
                    onFavourite={() => onFavourite(sticker.id)}
                    onPick={() => onFavourite(sticker.id)}
                  />
                  <button
                    type="button"
                    className="hub-expression-sticker-remove"
                    aria-label={`${text.sticker.delete}: ${sticker.title}`}
                    onClick={() => {
                      void confirm({
                        title: text.sticker.deleteConfirm,
                        description: `${text.sticker.delete}: ${sticker.title}`,
                        confirmLabel: text.sticker.delete,
                        tone: "danger",
                      }).then((answer) => {
                        if (answer.status === "confirmed") onDelete(sticker.id);
                      });
                    }}
                  >
                    ×
                  </button>
                </div>
                {/* Review M10: the name every send carries is the person's own, empty by default. */}
                <HubTextField
                  size="sm"
                  aria-label={text.sticker.name}
                  placeholder={text.sticker.name}
                  value={sticker.title}
                  onChange={(event) => onRename(sticker.id, event.target.value)}
                />
                {space !== undefined && (
                  <button
                    type="button"
                    className="hub-expression-sticker-space-add"
                    onClick={() => onAddToSpace(sticker)}
                  >
                    {text.sticker.space.addToPack}
                  </button>
                )}
              </div>
            ))}
          </div>
          {personal.length === 0 && <p>{text.sticker.none}</p>}
          <HubButton type="button" variant="secondary" size="sm" onClick={onImport}>
            {text.sticker.add}
          </HubButton>
        </section>
        <section>
          <h3>{text.sticker.favourites}</h3>
          <div className="hub-expression-sticker-grid">
            {favouriteStickers.map((sticker) => (
              <StickerTile
                key={sticker.id}
                title={sticker.title}
                source={{ kind: "personal", stickerId: sticker.id }}
                favourite
                onFavourite={() => onFavourite(sticker.id)}
                onPick={() => onFavourite(sticker.id)}
              />
            ))}
            {space !== undefined && favouritePackItems.map((item) => (
              <StickerTile
                key={item.createOperationId}
                title={item.title}
                source={{ kind: "space", spaceId: space.spaceId, packItem: item.createOperationId }}
                favourite
                onFavourite={() => onFavourite(spaceStickerKey(space.spaceId, item.messageId))}
                onPick={() => onFavourite(spaceStickerKey(space.spaceId, item.messageId))}
              />
            ))}
          </div>
          {favouriteStickers.length === 0 && favouritePackItems.length === 0 && (
            <p>{text.sticker.emptyFavourites}</p>
          )}
        </section>
        {space !== undefined && (
          <section>
            <h3>{text.sticker.space.pack}</h3>
            {pack === null ? null : !pack.enabled ? (
              <p>{text.sticker.space.notEnabled}</p>
            ) : (
              <div className="hub-expression-sticker-grid">
                {packItems.map((item) => (
                  <div key={item.createOperationId} className="hub-expression-sticker-tile">
                    <StickerTile
                      title={item.title}
                      source={{
                        kind: "space",
                        spaceId: space.spaceId,
                        packItem: item.createOperationId,
                      }}
                      favourite={favourites.includes(
                        spaceStickerKey(space.spaceId, item.messageId),
                      )}
                      onFavourite={() =>
                        onFavourite(spaceStickerKey(space.spaceId, item.messageId))
                      }
                      onPick={() => onFavourite(item.createOperationId)}
                    />
                    {space.canManageExpressions && (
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
                            if (answer.status === "confirmed") onRemoveFromSpace(item);
                          });
                        }}
                      >
                        ×
                      </button>
                    )}
                  </div>
                ))}
              </div>
            )}
            {pack !== null && pack.enabled && packItems.length === 0 && (
              <p>{text.sticker.noSpaceStickers}</p>
            )}
            {pack !== null && pack.maxItems > 0 && (
              <p className="hub-expression-sticker-bound">
                {packItems.length} / {pack.maxItems}
              </p>
            )}
            {pack !== null && !pack.enabled && (
              <HubButton
                type="button"
                variant="secondary"
                size="sm"
                disabled={
                  personal.length === 0 || !space.canManageExpressions || !space.canManageChannels
                }
                onClick={() => {
                  const first = personal[0];
                  if (first !== undefined) onAddToSpace(first);
                }}
              >
                {text.sticker.space.enable}
              </HubButton>
            )}
          </section>
        )}
      </div>
    </HubDialog>
  );
}
