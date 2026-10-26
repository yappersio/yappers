import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { anatomyProps } from "../../shared/ui/anatomy";
import { Apple, Flag, Hand, Hash, History, LayoutGrid, Leaf, Lightbulb, Plane, Smile, Trophy } from "lucide-react";
import { useId, useLayoutEffect, useMemo, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubToolbar } from "../../shared/ui/primitive/HubToolbar";
import { EmojiGlyph } from "../../shared/ui/EmojiGlyph";
import { loadEmojiGraphics, useEmojiGraphic } from "../../shared/emoji/emojiGraphics";

import { loadEmojiCatalog, useEmojiCatalog } from "./emojiCatalog";
import type { EmojiEntry } from "./emojiData";
import { emojiName, getEmojiVariants, pushRecentEmoji, readRecentEmoji, recentEmojiEntries,
  searchEmoji, selectEmojiTone, writeRecentEmoji } from "./emojiModel";
import { emojiToneStore, useEmojiTone, type EmojiTone } from "./emojiToneStore";
import { EmojiVirtualGrid, type EmojiGridItem } from "./EmojiVirtualGrid";
import { emojiPickerReturnKey } from "./emojiPickerFocus";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileEmojiPicker } from "../../mobile/MobileEmojiSheet";

type Category = "all" | "recent" | number;

/**
 * The tab the picker shows (owner 2026-10-03): a search looks through every emoji, so it shows All;
 * clearing it shows the tab the reader had chosen again.
 */
export function shownEmojiCategory(chosen: Category, searching: boolean): Category {
  return searching ? "all" : chosen;
}
const CATEGORY_ICONS: Readonly<Record<string, typeof Smile>> = {
  "smileys-emotion": Smile, "people-body": Hand, "animals-nature": Leaf,
  "food-drink": Apple, "travel-places": Plane, activities: Trophy, objects: Lightbulb,
  symbols: Hash, flags: Flag,
};
const TONES = [0, 1, 2, 3, 4, 5] as const;
const toneGlyph = (tone: EmojiTone) => "\u{1F44B}" + (tone === 0 ? "" : String.fromCodePoint(0x1F3FA + tone));

export interface EmojiPickerProps {
  onPick(emoji: string): void;
  disabled?: boolean;
  onOpenChange?(open: boolean): void;
  portal?: boolean;
  defaultOpen?: boolean;
}

export function handleEmojiSearchKey(event: { target: EventTarget; key: string; ctrlKey: boolean;
  altKey: boolean; metaKey: boolean; nativeEvent: { isComposing: boolean }; preventDefault(): void },
  first: EmojiEntry | undefined, pick: (entry: EmojiEntry) => void, focusGrid: () => void): void {
  // The wrapper also contains Clear: its native Enter/Space activation belongs to that button.
  if (typeof HTMLInputElement === "undefined" || !(event.target instanceof HTMLInputElement) ||
    event.target.type !== "search" || event.nativeEvent.isComposing || event.ctrlKey || event.altKey || event.metaKey) return;
  if (event.key === "ArrowDown" && first !== undefined) { event.preventDefault(); focusGrid(); }
  else if (event.key === "Enter") { event.preventDefault(); if (first !== undefined) pick(first); }
}

/** The existing picker surface, backed by one lazy full catalog and a bounded grid. */
export function EmojiPicker({ onPick, disabled = false, onOpenChange, portal = true,
  defaultOpen = false }: EmojiPickerProps) {
  const { messages } = useI18n();
  const text = messages.composer;
  if (isMobileRuntime() && portal) return <MobileEmojiPicker onPick={onPick} disabled={disabled}
    onOpenChange={onOpenChange} defaultOpen={defaultOpen} />;
  return <HubPopover label={text.emojiPickerLabel} size="lg" disabled={disabled} portal={portal}
    defaultOpen={defaultOpen} onOpenChange={onOpenChange} trigger={{ render: (props) => (
      <button {...anatomyProps("button", {
...(props),
"className": "hub-icon-button hub-icon-button-md",
"data-scope": "icon-button",
"data-part": "root",
"data-size": "md",
"data-tone": "neutral",
"data-action": "emoji",
"aria-label": text.emojiButton
})}>
        <span data-scope="icon-button" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon"><Smile /></span>
      </button>
    ) }} renderContent={({ close }) => <EmojiPickerBody onPick={(emoji) => {
      close({ focus: "preserve" }); onPick(emoji);
    }} />} />;
}

/** Shared by the composer and the reaction picker, within their existing popovers. */
export function EmojiPickerBody({ onPick, onClose }: { onPick(emoji: string): void; onClose?(): void }) {
  const mobile = isMobileRuntime();
  const [tonesOpen, setTonesOpen] = useState(false);
  const { locale, messages } = useI18n();
  const text = messages.composer;
  const state = useEmojiCatalog(true);
  const graphics = useEmojiGraphic("\u{1F44B}");
  const { catalog } = state;
  const tone = useEmojiTone();
  const [query, setQuery] = useState("");
  const [recents] = useState(readRecentEmoji);
  // Null until the reader picks a tab: Recently used while it holds any insertable emoji, else All.
  const [chosen, setCategory] = useState<Category | null>(null);
  const [variantOf, setVariantOf] = useState<EmojiEntry | null>(null);
  const [inspected, setInspected] = useState<string | null>(null);
  const [focusRequest, setFocusRequest] = useState<{ key: string; serial: number } | null>(null);
  const focusSerial = useRef(0);
  const pendingFocus = useRef<{ preferred?: string; baseChar?: string; serial: number } | null>(null);
  const root = useRef<HTMLDivElement | null>(null);
  const resultsId = useId();
  const searching = query.trim() !== "";
  const hasRecents = useMemo(() => catalog !== null &&
    recentEmojiEntries(recents, catalog).some((entry) => entry.group !== 2), [catalog, recents]);
  const category = shownEmojiCategory(chosen === "recent" && !hasRecents ? "all" : chosen ?? (hasRecents ? "recent" : "all"), searching);
  const ready = catalog !== null && graphics.phase === "ready";
  const busy = state.phase === "idle" || state.phase === "loading" || graphics.phase === "idle" || graphics.phase === "loading";
  const entries = useMemo(() => {
    if (catalog === null || !ready) return [];
    if (variantOf !== null) return getEmojiVariants(variantOf, catalog).filter((entry) => entry.group !== 2);
    const recent = recentEmojiEntries(recents, catalog);
    const candidates = searching ? searchEmoji(query, catalog) : category === "recent" ? recent :
      category === "all" ? [...recent, ...catalog.entries] : catalog.entries.filter((entry) => entry.group === category);
    const seen = new Set<string>();
    // Isolated tone and hair components are controls/data, never standalone insertions.
    return candidates.filter((entry) => entry.group !== 2)
      .map((entry) => selectEmojiTone(entry, tone, catalog)).filter((entry) => {
      if (seen.has(entry.char)) return false;
      seen.add(entry.char); return true;
    });
  }, [catalog, category, query, ready, recents, searching, tone, variantOf]);
  const byKey = useMemo(() => new Map(entries.map((entry) => [entry.char, entry])), [entries]);
  const preview = (inspected === null ? undefined : byKey.get(inspected)) ?? entries[0] ?? null;
  const variants = catalog !== null && preview !== null ? getEmojiVariants(preview, catalog) : [];
  const heading = variantOf !== null ? text.emojiVariantsTitle(emojiName(variantOf, locale)) :
    searching ? text.emojiResults(entries.length) : category === "recent" ? text.emojiRecent :
      typeof category === "number" ? text.emojiCategoryLabel(catalog?.categories.find((group) => group.id === category)?.key ?? "") : text.emojiAll;
  const items = useMemo<EmojiGridItem[]>(() => entries.map((entry) => ({ key: entry.char,
    char: entry.char, baseChar: entry.baseChar ?? entry.char, label: text.pickEmoji(emojiName(entry, locale)),
    hasVariants: catalog !== null && getEmojiVariants(entry, catalog).length > 1,
  })), [catalog, entries, locale, text]);
  useLayoutEffect(() => {
    const request = pendingFocus.current;
    if (request === null || items.length === 0) return;
    pendingFocus.current = null;
    const key = emojiPickerReturnKey(items, request.preferred, request.baseChar);
    if (key !== undefined) setFocusRequest({ key, serial: request.serial });
  }, [items]);

  const focusSearch = () => root.current?.querySelector<HTMLInputElement>('input[type="search"]')?.focus();
  const chooseCategory = (next: Category) => {
    pendingFocus.current = null; setFocusRequest(null);
    setCategory(next); setQuery(""); setVariantOf(null); setInspected(null);
  };
  const pick = (entry: EmojiEntry) => {
    if (entry.group === 2) return;
    writeRecentEmoji(pushRecentEmoji(readRecentEmoji(), entry.char));
    onPick(entry.char);
  };
  const inspectVariants = (entry: EmojiEntry) => {
    if (entry.group === 2) return;
    pendingFocus.current = { preferred: entry.char, baseChar: entry.baseChar ?? entry.char, serial: ++focusSerial.current };
    setVariantOf(entry); setInspected(null);
  };

  const categories = [{ id: "all", label: text.emojiAll, value: "all" as Category, icon: LayoutGrid },
    { id: "recent", label: text.emojiRecent, value: "recent" as Category, icon: History },
    ...(catalog?.categories.filter((group) => group.key !== "component").map((group) => ({
      id: String(group.id), label: text.emojiCategoryLabel(group.key), value: group.id as Category,
      icon: CATEGORY_ICONS[group.key] ?? Smile,
    })) ?? [])];

  return <div ref={root} data-scope="emoji-picker" data-part="root" data-state={ready ? "ready" : busy ? "loading" : "failed"} className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-root">
    <div data-scope="emoji-picker" data-part="search" onKeyDown={(event) =>
      handleEmojiSearchKey(event, entries[0], pick, () =>
        root.current?.querySelector<HTMLButtonElement>('[data-part="emoji"][tabindex="0"]')?.focus())} className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-search">
      <HubSearchField value={query} onValueChange={(next) => {
        pendingFocus.current = null; setFocusRequest(null);
        setQuery(next); setVariantOf(null); setInspected(null);
      }} clearLabel={text.emojiClearSearch} label={text.emojiSearchLabel} placeholder={text.emojiSearchPlaceholder}
        busy={busy} aria-describedby={resultsId} />
      {mobile && <HubIconButton label={text.emojiTone} pressed={tonesOpen} icon={<EmojiGlyph char={toneGlyph(tone)} />} onClick={() => setTonesOpen(!tonesOpen)} />}
      {mobile && onClose && <HubIconButton label={messages.common.close} icon={<CloseIcon aria-hidden="true" />} onClick={onClose} />}
    </div>
    <div data-scope="emoji-picker" data-part="categories" className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-categories">
      {catalog === null ? <HubSkeleton shape="line" width="long" /> :
        <HubToolbar label={text.emojiCategories} items={categories.map(({ id, label, value, icon: Icon }) => ({
          id, content: <HubIconButton size="sm" label={label} icon={<Icon aria-hidden="true" />}
            pressed={category === value && variantOf === null} onClick={() => chooseCategory(value)} />,
        }))} />}
    </div>
    {(!mobile || tonesOpen) && <div data-scope="emoji-picker" data-part="tones" className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-tones">
      <HubSegmented label={text.emojiTone} value={String(tone)} disabled={!ready}
        onValueChange={(value) => {
          const next = TONES.find((candidate) => String(candidate) === value);
          if (next !== undefined) {
            pendingFocus.current = null; setFocusRequest(null);
            emojiToneStore.getState().setTone(next); setInspected(null); setTonesOpen(false);
          }
        }} options={TONES.map((value) => ({ value: String(value), label: <>
          <span aria-hidden="true"><EmojiGlyph char={toneGlyph(value)} /></span>
          <span className="hub-visually-hidden">{text.emojiToneLabels[value]}</span>
        </> }))} />
    </div>}
    <div data-scope="emoji-picker" data-part="heading" className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-heading">
      {variantOf !== null && <HubButton type="button" variant="link" size="xs" onClick={() => {
        pendingFocus.current = { preferred: variantOf.char, baseChar: variantOf.baseChar ?? variantOf.char,
          serial: ++focusSerial.current };
        setVariantOf(null); setInspected(null);
      }}>{text.emojiBack}</HubButton>}
      <span data-type="caption">{heading}</span>
    </div>
    <span id={resultsId} data-scope="emoji-picker" data-part="results" role="status" aria-live="polite" className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-results">
      {busy ? text.emojiLoading : searching ? text.emojiResults(entries.length) : ""}
    </span>
    {!ready ? <div data-scope="emoji-picker" data-part="loading" role="status" className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-loading">
      {busy ? <HubSpinner size={24} label={text.emojiLoading} /> : <>
        <span>{text.emojiLoadFailed}</span>
        <HubButton type="button" variant="link" size="sm" onClick={() => {
          void Promise.all([loadEmojiCatalog(), loadEmojiGraphics()]).catch(() => undefined);
        }}>
          {text.emojiRetry}
        </HubButton>
      </>}
    </div> : entries.length === 0 ? <p data-scope="emoji-picker" data-part="empty" className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-empty">{text.emojiNone}</p> :
      <EmojiVirtualGrid key={`${category}:${query}:${variantOf?.char ?? "base"}`} items={items}
        focusRequest={focusRequest} onFocusDelivered={() => setFocusRequest(null)}
        label={heading} onFocusSearch={focusSearch}
        onInspect={(item) => setInspected(item.key)} onVariants={(item) => {
          const entry = byKey.get(item.key); if (entry !== undefined) inspectVariants(entry);
        }} onPick={(item) => { const entry = byKey.get(item.key); if (entry !== undefined) pick(entry); }} />}
    {!mobile && <div data-scope="emoji-picker" data-part="preview" className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-preview">
      <span data-scope="emoji-picker" data-part="preview-glyph" aria-hidden="true" className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-preview-glyph">
        {preview !== null && <EmojiGlyph char={preview.char} />}
      </span>
      <span data-scope="emoji-picker" data-part="preview-copy" className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-preview-copy">
        <span data-type="caption" dir="auto">{preview === null ? "" : emojiName(preview, locale)}</span>
        <span data-type="meta" dir="ltr" translate="no">{preview === null ? "" : `:${preview.shortcode}:`}</span>
      </span>
      <HubButton type="button" variant="quiet" size="xs" disabled={preview === null || variants.length < 2 || variantOf !== null}
        onClick={() => { if (preview !== null) inspectVariants(preview); }}>{text.emojiVariants}</HubButton>
    </div>}
  </div>;
}
