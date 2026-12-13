import { FileArchive, ImagePlus, Link2, Plus, Settings2, Shapes, Sparkles, Star } from "lucide-react";
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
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
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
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
  const [pack, setPack] = useState<{ spaceId: string; value: ScopedExpressionsList } | null>(null);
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
    setPack(null);
    if (spaceId === undefined) {
      return;
    }
    let live = true;
    scopedExpressionsList(spaceId)
      .then((value) => {
        if (live) setPack({ spaceId, value });
      })
      .catch(() => {
        if (live) setPack(null);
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
  const spaceItems = (pack && pack.spaceId === spaceId ? pack.value.items : []).filter((item) =>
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

  // Every pack as one section of the list, in tab order: favourites first (there is no recent
  // list yet), then the bundled packs, the person's own and the Space's.
  const sections: StickerSection[] = [];
  const spaceTiles = spaceStickerSections(spaceId, spaceItems, document.favourites, toggleFavourite, onPick);
  if (favourites.length > 0 || spaceTiles.favourites.length > 0) {
    sections.push({
      id: "favourites",
      title: text.sticker.favourites,
      icon: "favourites",
      tiles: [...favourites.map((sticker): StickerTileDef => ({
        key: `favourite:${sticker.id}`,
        title: sticker.title,
        source: { kind: "personal", stickerId: sticker.id },
        favourite: true,
        onFavourite: () => toggleFavourite(sticker.id),
        onPick: () => void onPick?.({ kind: "personal", stickerId: sticker.id, title: sticker.title }),
      })), ...spaceTiles.favourites],
    });
  }
  for (const { pack: builtin, stickers } of builtinPacks) {
    sections.push({
      id: `builtin:${builtin.id}`,
      title: builtin.title[locale],
      icon: { kind: "builtin", sticker: stickers[0] },
      tiles: stickers.map((sticker) => ({
        key: builtinStickerKey(sticker),
        title: sticker.title,
        source: { kind: "builtin", sticker },
        onPick: () => void pickBuiltin(sticker),
      })),
    });
  }
  for (const { pack: own, stickers } of personalPacks) {
    sections.push({
      id: `personal:${own.id}`,
      title: packDisplayTitle(own, locale, text.packs.defaultTitle),
      icon: { kind: "personal", stickerId: stickers[0].id },
      tiles: stickers.map((sticker) => ({
        key: sticker.id,
        title: sticker.title,
        source: { kind: "personal", stickerId: sticker.id },
        favourite: document.favourites.includes(sticker.id),
        onFavourite: () => toggleFavourite(sticker.id),
        onPick: () =>
          void onPick?.({
            kind: "personal",
            stickerId: sticker.id,
            title: sticker.title,
            ...(own.public ? { packId: own.id } : {}),
          }),
      })),
    });
  }
  if (space !== undefined && spaceItems.length > 0) {
    sections.push({
      id: "space",
      title: text.sticker.space.pack,
      icon: { kind: "space", spaceId: space.spaceId, packItem: spaceItems[0].createOperationId },
      tiles: spaceTiles.tiles,
    });
  }

  return (
    <div
      data-scope="expression-picker"
      data-part="sticker"
      className="hub-has-scope hub-scope-expression-picker hub-has-part hub-part-sticker"
    >
      <div className="hub-expression-sticker-toolbar">
        <HubSearchField
          value={query}
          onValueChange={setQuery}
          clearLabel={messages.composer.emojiClearSearch}
          label={text.sticker.search}
          placeholder={text.sticker.search}
        />
        <HubMenu
          label={text.sticker.addMenu}
          trigger={{ kind: "icon", icon: <Plus aria-hidden="true" size={16} />, size: "sm" }}
          items={[
            { id: "add", label: text.sticker.add, icon: <ImagePlus aria-hidden="true" size={16} />, onSelect: () => setAdding(true) },
            { id: "make", label: text.maker.open, icon: <Sparkles aria-hidden="true" size={16} />, onSelect: () => setMaking(true) },
            { id: "file", label: text.importFile.open, icon: <FileArchive aria-hidden="true" size={16} />, onSelect: () => setImportingPack("file") },
            { id: "link", label: text.importLink.open, icon: <Link2 aria-hidden="true" size={16} />, onSelect: () => setImportingPack("link") },
          ]}
        />
        <ManageStickersButton label={text.sticker.manage} />
      </div>
      <StickerSections
        sections={sections}
        searching={search !== ""}
        resultsLabel={text.sticker.search}
        addPackLabel={text.sticker.addPack}
        packsLabel={text.sticker.packs}
        onAddPack={() => setChoosingPack(true)}
      />
      {personalCount === 0 && spaceItems.length === 0 && builtinPacks.length === 0 && (
        <p className="hub-expression-sticker-note">{text.sticker.none}</p>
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

/** One tile of the picker grid. */
interface StickerTileDef {
  key: string;
  title: string;
  source: TileSource;
  /** Omitted for a built-in sticker, which has no favourite. */
  favourite?: boolean;
  onFavourite?(): void;
  onPick(): void;
}

/** Both sections share the live item's send and favourite actions. */
export function spaceStickerSections(
  spaceId: string | undefined,
  items: readonly Pick<ScopedExpressionsList["items"][number], "messageId" | "createOperationId" | "title">[],
  favourites: readonly string[],
  toggle: (key: string) => void,
  pick?: (sticker: PickedSticker) => void | Promise<void>,
) {
  const tiles: StickerTileDef[] = spaceId === undefined ? [] : items.map((item) => {
    const key = spaceStickerKey(spaceId, item.messageId);
    return {
      key, title: item.title,
      source: { kind: "space", spaceId, packItem: item.createOperationId },
      favourite: favourites.includes(key),
      onFavourite: () => toggle(key),
      onPick: () => void pick?.({ kind: "space", packItem: item.createOperationId, title: item.title }),
    };
  });
  return { tiles, favourites: tiles.filter(tile => tile.favourite).map(tile => ({ ...tile, key: `favourite:${tile.key}` })) };
}

/** One pack: a tab in the pack row and a section of the list. */
interface StickerSection {
  id: string;
  title: string;
  /** The tab's picture: the pack's first sticker, or the star of the favourites. */
  icon: TileSource | "favourites";
  tiles: StickerTileDef[];
}

/** The picker grid's columns: three stickers a row, as Telegram shows them. */
const STICKER_COLUMNS = 3;

/**
 * The packs as a sideways tab row over one list of sections (Telegram's sticker panel, owner
 * 2026-12-04): a tab scrolls its pack into view, scrolling the list moves the active tab, and a
 * search shows its matches as one grid instead. Arrow keys move along the tabs and through the
 * grid; Enter sends the focused sticker.
 */
function StickerSections({
  sections,
  searching,
  resultsLabel,
  addPackLabel,
  packsLabel,
  onAddPack,
}: {
  sections: readonly StickerSection[];
  searching: boolean;
  resultsLabel: string;
  addPackLabel: string;
  packsLabel: string;
  onAddPack(): void;
}) {
  const listId = useId();
  const list = useRef<HTMLDivElement | null>(null);
  const tabs = useRef<HTMLDivElement | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const current = sections.some((section) => section.id === active) ? active : sections[0]?.id ?? null;
  const sectionId = (id: string) => `${listId}-${id.replace(/[^\w-]/g, "_")}`;

  // The tab row's faded edges show only where there is more to scroll to.
  const markEdges = useCallback(() => {
    const row = tabs.current;
    if (row === null) return;
    const room = row.scrollWidth - row.clientWidth;
    const position = Math.abs(row.scrollLeft);
    row.toggleAttribute("data-scroll-before", position > 1);
    row.toggleAttribute("data-scroll-after", room > 1 && position < room - 1);
  }, []);
  useLayoutEffect(markEdges, [markEdges, sections.length, searching]);

  const revealTab = (id: string) => {
    tabs.current
      ?.querySelector<HTMLElement>(`[data-section-tab="${CSS.escape(id)}"]`)
      ?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  };

  const showSection = (id: string) => {
    setActive(id);
    const scroller = list.current;
    const target = window.document.getElementById(sectionId(id));
    if (scroller !== null && target !== null) scroller.scrollTop = Math.min(
      target.offsetTop, scroller.scrollHeight - scroller.clientHeight,
    );
    revealTab(id);
  };

  const onListScroll = () => {
    const scroller = list.current;
    if (scroller === null || searching) return;
    let next: string | null = sections[0]?.id ?? null;
    for (const section of sections) {
      const element = window.document.getElementById(sectionId(section.id));
      if (element !== null && element.offsetTop <= scroller.scrollTop + 8) next = section.id;
    }
    const max = scroller.scrollHeight - scroller.clientHeight;
    if (max > 0 && scroller.scrollTop >= max - 1) next = sections.at(-1)?.id ?? null;
    if (next !== null && next !== current) {
      setActive(next);
      revealTab(next);
    }
  };

  const onTabKey = (event: KeyboardEvent<HTMLDivElement>) => {
    const all = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    const at = all.indexOf(event.target as HTMLButtonElement);
    if (at < 0) return;
    const rtl = getComputedStyle(event.currentTarget).direction === "rtl";
    const step = { ArrowRight: rtl ? -1 : 1, ArrowLeft: rtl ? 1 : -1 }[event.key];
    const index = event.key === "Home" ? 0 : event.key === "End" ? all.length - 1
      : step === undefined ? -1 : (at + step + all.length) % all.length;
    if (index < 0) return;
    event.preventDefault();
    all[index].focus();
    showSection(all[index].dataset.sectionTab ?? "");
  };

  return (
    <>
      {!searching && sections.length > 0 && (
        <div className="hub-expression-sticker-packs">
          <div
            ref={tabs}
            role="tablist"
            aria-label={packsLabel}
            className="hub-expression-sticker-tabs"
            onKeyDown={onTabKey}
            onScroll={markEdges}
            onWheel={(event) => {
              // The wheel turns the row sideways; a sideways swipe already does.
              if (Math.abs(event.deltaY) > Math.abs(event.deltaX)) event.currentTarget.scrollLeft += event.deltaY;
            }}
          >
            {sections.map((section) => (
              <PackTab
                key={section.id}
                section={section}
                selected={section.id === current}
                controls={sectionId(section.id)}
                onSelect={() => showSection(section.id)}
              />
            ))}
          </div>
          <HubIconButton
            label={addPackLabel}
            icon={<Plus aria-hidden="true" size={16} />}
            size="sm"
            aria-haspopup="dialog"
            onClick={onAddPack}
          />
        </div>
      )}
      <div
        ref={list}
        className="hub-expression-sticker-list"
        onScroll={onListScroll}
        onKeyDown={moveInGrid}
      >
        {searching ? (
          <section className="hub-expression-sticker-section">
            <StickerGrid label={resultsLabel} tiles={sections.flatMap((section) => section.tiles)} />
          </section>
        ) : (
          sections.map((section) => (
            <section
              key={section.id}
              id={sectionId(section.id)}
              role="tabpanel"
              aria-label={section.title}
              className="hub-expression-sticker-section"
            >
              <h3 data-type="caption" className="hub-expression-sticker-heading">{section.title}</h3>
              <StickerGrid label={section.title} tiles={section.tiles} />
            </section>
          ))
        )}
        {sections.length === 0 && !searching && (
          <div className="hub-expression-sticker-grid">
            <div className="hub-expression-sticker-tile">
              <button
                type="button"
                aria-haspopup="dialog"
                className="hub-expression-sticker-add"
                onClick={onAddPack}
              >
                <Plus aria-hidden="true" size={18} />
                <span>{addPackLabel}</span>
              </button>
            </div>
          </div>
        )}
      </div>
    </>
  );
}

function StickerGrid({ label, tiles }: { label: string; tiles: readonly StickerTileDef[] }) {
  return (
    <div
      role="list"
      aria-label={label}
      className="hub-expression-sticker-grid"
    >
      {tiles.map((tile) => (
        <StickerTile
          key={tile.key}
          title={tile.title}
          source={tile.source}
          favourite={tile.favourite}
          onFavourite={tile.onFavourite}
          onPick={tile.onPick}
        />
      ))}
    </div>
  );
}

/**
 * Arrow keys over the picker's stickers: sideways along the reading order, up and down by one
 * row of three, from one pack's grid on to the next one's same column. Enter is the button's own.
 */
function moveInGrid(event: KeyboardEvent<HTMLDivElement>) {
  const from = event.target instanceof HTMLElement ? event.target : null;
  if (from === null || !from.matches(".hub-expression-sticker-pick")) return;
  const grids = Array.from(event.currentTarget.querySelectorAll<HTMLElement>(".hub-expression-sticker-grid"));
  const cellsOf = (grid: HTMLElement) =>
    Array.from(grid.querySelectorAll<HTMLButtonElement>(".hub-expression-sticker-pick"));
  const gridAt = grids.findIndex((grid) => grid.contains(from));
  if (gridAt < 0) return;
  const cells = cellsOf(grids[gridAt]);
  const at = cells.indexOf(from as HTMLButtonElement);
  const rtl = getComputedStyle(event.currentTarget).direction === "rtl";
  let target: HTMLButtonElement | undefined;
  const flat = grids.flatMap(cellsOf);
  const flatAt = flat.indexOf(from as HTMLButtonElement);
  switch (event.key) {
    case "ArrowRight":
      target = flat[flatAt + (rtl ? -1 : 1)];
      break;
    case "ArrowLeft":
      target = flat[flatAt + (rtl ? 1 : -1)];
      break;
    case "ArrowDown": {
      const column = at % STICKER_COLUMNS;
      if (at + STICKER_COLUMNS < cells.length) target = cells[at + STICKER_COLUMNS];
      else if (Math.floor(at / STICKER_COLUMNS) < Math.floor((cells.length - 1) / STICKER_COLUMNS)) target = cells[cells.length - 1];
      else {
        const next = grids[gridAt + 1] === undefined ? [] : cellsOf(grids[gridAt + 1]);
        target = next[Math.min(column, next.length - 1)];
      }
      break;
    }
    case "ArrowUp": {
      const column = at % STICKER_COLUMNS;
      if (at - STICKER_COLUMNS >= 0) target = cells[at - STICKER_COLUMNS];
      else {
        const previous = grids[gridAt - 1] === undefined ? [] : cellsOf(grids[gridAt - 1]);
        const lastRow = Math.floor((previous.length - 1) / STICKER_COLUMNS) * STICKER_COLUMNS;
        target = previous[Math.min(lastRow + column, previous.length - 1)];
      }
      break;
    }
    default:
      return;
  }
  event.preventDefault();
  target?.focus();
  target?.scrollIntoView?.({ block: "nearest" });
}

function PackTab({
  section,
  selected,
  controls,
  onSelect,
}: {
  section: StickerSection;
  selected: boolean;
  controls: string;
  onSelect(): void;
}) {
  return (
    <HubTooltip content={section.title}>
      <button
        type="button"
        role="tab"
        aria-label={section.title}
        aria-selected={selected}
        aria-controls={controls}
        tabIndex={selected ? 0 : -1}
        data-section-tab={section.id}
        className="hub-expression-sticker-tab"
        onClick={onSelect}
      >
        {section.icon === "favourites" ? (
          <Star aria-hidden="true" size={18} fill="currentColor" />
        ) : (
          <PackTabPicture source={section.icon} />
        )}
      </button>
    </HubTooltip>
  );
}

function PackTabPicture({ source }: { source: TileSource }) {
  const { picture, sentinel } = useStickerSource<HTMLSpanElement>(source);
  return (
    <span ref={sentinel} aria-hidden="true">
      {picture === null ? <Shapes aria-hidden="true" size={18} /> : <StickerImage source={picture} alt="" />}
    </span>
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
  const { picture, sentinel, failed, retry } = useStickerSource(source);
  return (
    <div ref={sentinel} role="listitem" className="hub-expression-sticker-tile">
      <button
        type="button"
        aria-label={failed ? messages.common.retry : `${title === "" ? text.sticker.replyExcerpt : title}, ${text.sticker.replyExcerpt}`}
        className="hub-expression-sticker-pick"
        onClick={failed ? retry : onPick}
        disabled={picture === null && !failed}
      >
        {picture === null ? (
          <span className="hub-expression-sticker-broken">{failed ? messages.common.retry : messages.common.loading}</span>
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

export function useStickerSource<T extends HTMLElement = HTMLDivElement>(source: TileSource) {
  const [picture, setPicture] = useState<StickerSource | null>(null);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [sentinel, near] = useNearView<T>();
  const key =
    source.kind === "personal"
      ? `personal:${source.stickerId}`
      : source.kind === "space"
        ? `space:${source.spaceId}:${source.packItem}`
        : builtinStickerKey(source.sticker);
  useEffect(() => {
    setPicture(null);
    setFailed(false);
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
        if (live) setFailed(true);
      });
    return () => {
      live = false;
      if (created !== null) URL.revokeObjectURL(created);
    };
    // The key names the exact bytes; the source object itself is recreated per render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, near, attempt]);
  return { picture, sentinel, failed, retry: () => setAttempt((n) => n + 1) };
}

/**
 * "Manage stickers": an icon button to Settings → Stickers, where the person's packs live (a
 * Space's own pack is managed in its settings → Expressions). It opens for the account the
 * current route belongs to.
 */
function ManageStickersButton({ label }: { label: string }) {
  return useInRouterContext() ? <RoutedManageStickersButton label={label} /> : null;
}

function RoutedManageStickersButton({ label }: { label: string }) {
  const navigate = useNavigate();
  const accountId = (useLocation().state as Partial<ProductLocationState> | null)?.accountId;
  if (typeof accountId !== "string") return null;
  return (
    <HubIconButton
      label={label}
      icon={<Settings2 aria-hidden="true" size={16} />}
      size="sm"
      onClick={() => void navigate(buildSettingsRoute("stickers"), { state: productLocationState(accountId) })}
    />
  );
}
