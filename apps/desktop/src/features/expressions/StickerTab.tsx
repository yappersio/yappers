import { FileArchive, Link2, Plus, Settings2, Sparkles, Star } from "lucide-react";
import { useEffect, useState } from "react";
import { useInRouterContext, useLocation, useNavigate } from "react-router";

import {
  buildSettingsRoute,
  productLocationState,
  type ProductLocationState,
} from "../../app/router/routeDescriptors";
import {
  expressionsStickerBytes,
  scopedExpressionsItemBytes,
  scopedExpressionsList,
  type ScopedExpressionsList,
} from "../../bridge/scopedExpressionsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { toast } from "../../shared/ui/overlay/toast";
import { AddPackDialog } from "./AddPackDialog";
import { MakePackDialog } from "./MakePackDialog";
import { AddStickerDialog } from "./AddStickerDialog";
import { ImportPackDialog } from "./ImportPackDialog";
import {
  packDisplayTitle,
  packStickers,
  spaceStickerKey,
  usePersonalStickers,
} from "./personalStickerStore";
import { StickerCatalogDialog } from "./StickerCatalogDialog";
import {
  BUILTIN_STICKER_PACKS,
  builtinStickerBytes,
  builtinStickerId,
  builtinStickerKey,
  type BuiltinSticker,
} from "./builtinStickerPacks";
import {
  StickerImage,
  stickerSource,
  useNearView,
  type StickerSource,
} from "./StickerImage";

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
export type TileSource =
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
  const toggleFavourite = usePersonalStickers((state) => state.toggleFavourite);
  const [query, setQuery] = useState("");
  const [pack, setPack] = useState<ScopedExpressionsList | null>(null);
  const [choosingPack, setChoosingPack] = useState(false);
  const [adding, setAdding] = useState(false);
  const [importingPack, setImportingPack] = useState<"link" | "file" | null>(null);
  const [making, setMaking] = useState(false);
  const [cataloging, setCataloging] = useState(false);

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
  }, [spaceId]);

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
  const favourites = document.stickers.filter(
    (sticker) => document.favourites.includes(sticker.id) && matches(sticker.title, sticker.keywords),
  );
  const spaceItems = (pack?.items ?? []).filter((item) =>
    item.title.toLocaleLowerCase(locale).includes(search),
  );
  const builtinPacks = BUILTIN_STICKER_PACKS.map((builtin) => ({
    pack: builtin,
    stickers: builtin.stickers.filter((sticker) => matches(sticker.title, sticker.emoji)),
  })).filter((entry) => entry.stickers.length > 0);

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
        <HubButton type="button" variant="ghost" size="sm" onClick={() => setMaking(true)}>
          <Sparkles aria-hidden="true" size={14} /> {text.maker.open}
        </HubButton>
        <HubButton type="button" variant="ghost" size="sm" onClick={() => setImportingPack("file")}>
          <FileArchive aria-hidden="true" size={14} /> {text.importFile.open}
        </HubButton>
        <HubButton type="button" variant="ghost" size="sm" onClick={() => setImportingPack("link")}>
          <Link2 aria-hidden="true" size={14} /> {text.importLink.open}
        </HubButton>
        <ManageStickersLink label={text.sticker.manage} />
      </div>
      <div className="hub-expression-sticker-list">
        {favourites.length > 0 && (
          <section className="hub-expression-sticker-section">
            <h3 data-type="caption" className="hub-expression-sticker-heading">{text.sticker.favourites}</h3>
            <div
              role="grid"
              aria-label={text.sticker.favourites}
              aria-rowcount={Math.ceil(favourites.length / 4)}
              aria-colcount={4}
              className="hub-expression-sticker-grid"
            >
              {favourites.map((sticker) => (
                <StickerTile
                  key={`favourite:${sticker.id}`}
                  title={sticker.title}
                  source={{ kind: "personal", stickerId: sticker.id }}
                  favourite
                  onFavourite={() => toggleFavourite(sticker.id)}
                  onPick={() => void onPick?.({ kind: "personal", stickerId: sticker.id, title: sticker.title })}
                />
              ))}
            </div>
          </section>
        )}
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
              {packDisplayTitle(own, locale, text.packs.defaultTitle)}
            </h3>
            <div
              role="grid"
              aria-label={packDisplayTitle(own, locale, text.packs.defaultTitle)}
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
        <section className="hub-expression-sticker-section">
          <div
            role="grid"
            aria-label={text.sticker.addPack}
            aria-rowcount={1}
            aria-colcount={1}
            className="hub-expression-sticker-grid"
          >
            <div className="hub-expression-sticker-tile">
              <button
                type="button"
                role="gridcell"
                aria-haspopup="dialog"
                className="hub-expression-sticker-add"
                onClick={() => setChoosingPack(true)}
              >
                <Plus aria-hidden="true" size={18} />
                <span>{text.sticker.addPack}</span>
              </button>
            </div>
          </div>
        </section>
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
      {choosingPack && (
        <AddPackDialog
          open
          onClose={() => setChoosingPack(false)}
          onAddSticker={() => {
            setChoosingPack(false);
            setAdding(true);
          }}
          onImport={(from) => {
            setChoosingPack(false);
            setImportingPack(from);
          }}
          onBrowsePacks={() => {
            setChoosingPack(false);
            setCataloging(true);
          }}
        />
      )}
      {adding && (
        <AddStickerDialog
          open
          onClose={() => setAdding(false)}
          onBrowsePacks={() => {
            setAdding(false);
            setCataloging(true);
          }}
        />
      )}
      {importingPack !== null && (
        <ImportPackDialog open from={importingPack} onClose={() => setImportingPack(null)} />
      )}
      {making && <MakePackDialog open onClose={() => setMaking(false)} />}
      {cataloging && <StickerCatalogDialog open onClose={() => setCataloging(false)} />}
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
  const { picture, sentinel } = useStickerSource(source);
  return (
    <div className="hub-expression-sticker-tile">
      <span ref={sentinel} aria-hidden="true" />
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

export function useStickerSource(source: TileSource) {
  const [picture, setPicture] = useState<StickerSource | null>(null);
  const [sentinel, near] = useNearView<HTMLSpanElement>();
  const key =
    source.kind === "personal"
      ? `personal:${source.stickerId}`
      : source.kind === "space"
        ? `space:${source.spaceId}:${source.packItem}`
        : builtinStickerKey(source.sticker);
  useEffect(() => {
    if (!near) return undefined;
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
  }, [key, near]);
  return { picture, sentinel };
}

/**
 * "Manage stickers": a link to Settings → Stickers, where the person's packs
 * live (a Space's own pack is managed in its settings → Expressions). It
 * opens for the account the current route belongs to.
 */
function ManageStickersLink({ label }: { label: string }) {
  return useInRouterContext() ? <RoutedManageStickersLink label={label} /> : null;
}

function RoutedManageStickersLink({ label }: { label: string }) {
  const navigate = useNavigate();
  const accountId = (useLocation().state as Partial<ProductLocationState> | null)?.accountId;
  if (typeof accountId !== "string") return null;
  return (
    <HubButton
      type="button"
      variant="ghost"
      size="sm"
      onClick={() => void navigate(buildSettingsRoute("stickers"), { state: productLocationState(accountId) })}
    >
      <Settings2 aria-hidden="true" size={14} /> {label}
    </HubButton>
  );
}
