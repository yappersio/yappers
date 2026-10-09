import { anatomyClass } from "../anatomy";
// The icon picker (T11): choose one icon of the fantasy library, or none. A search field (name,
// id and search words, English and Turkish), a category tab strip, a scrolling grid the arrow
// keys walk, and a "No icon" button that stays reachable while searching. Built for the role
// badge, Space icon and channel icon forms; every look colours it from its own tokens.
//
// The grid is a listbox of `option` buttons with one roving tab stop; Enter and Space choose.
// Category tabs filter the search: while a query is active each tab shows how many of its icons
// match. `IconPickerView` renders from props only (markup tests); `IconPicker` connects it to
// the lazy registry, the catalog and its own search state.

import "./iconPicker.css";

import { Ban } from "lucide-react";
import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { iconDisplayName } from "../icons/game/displayName";
import { gameIconDef, useGameIcons, type GameIconsLoad } from "../icons/game/registry";
import { HubButton } from "../primitive/HubButton";
import { HubEmptyState } from "../primitive/HubEmptyState";
import { HubSearchField } from "../primitive/HubSearchField";
import { HubSpinner } from "../primitive/HubSpinner";
import { isAppShortcutChord } from "../primitive/toolbarModel";
import { CategoryTabs, categoryTabId } from "./CategoryTabs";
import { IconOption } from "./IconOption";
import {
  ALL_ICONS,
  countByCategory,
  filterByCategory,
  gridMove,
  resolveActiveIcon,
  searchGameIcons,
  type GridShape,
  type IconCategoryFilter,
  type IconPickerText,
} from "./iconPickerModel";

export interface IconPickerProps {
  /** The chosen icon's id; `null` is "no icon". */
  value: string | null;
  onValueChange(value: string | null): void;
  /** Offers the "No icon" button (default true). */
  allowNone?: boolean;
  /** The icon list's accessible name; the catalog's "Icons" by default. */
  label?: string;
  className?: string;
}

export function IconPicker({
  value,
  onValueChange,
  allowNone = true,
  label,
  className,
}: IconPickerProps) {
  const { messages } = useI18n();
  const load = useGameIcons();
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<IconCategoryFilter>(ALL_ICONS);
  const [activeId, setActiveId] = useState<string | undefined>(undefined);
  return (
    <IconPickerView
      load={load}
      text={messages.iconPicker}
      value={value}
      query={query}
      category={category}
      activeId={activeId}
      allowNone={allowNone}
      label={label}
      className={className}
      onQueryChange={setQuery}
      onCategoryChange={setCategory}
      onActiveChange={setActiveId}
      onValueChange={onValueChange}
    />
  );
}

export interface IconPickerViewProps {
  load: GameIconsLoad;
  text: IconPickerText;
  value: string | null;
  query: string;
  category: IconCategoryFilter;
  /** The option the user moved the grid's tab stop to, if any. */
  activeId: string | undefined;
  allowNone: boolean;
  label?: string;
  className?: string;
  onQueryChange(query: string): void;
  onCategoryChange(category: IconCategoryFilter): void;
  onActiveChange(id: string): void;
  onValueChange(value: string | null): void;
}

export function IconPickerView(props: IconPickerViewProps) {
  const { load, text, value, query, category, activeId, allowNone, label, className } = props;
  const panelId = useId();
  const listRef = useRef<HTMLDivElement>(null);
  const [hint, setHint] = useState<string | null>(null);

  // The cells' handlers never change, so a memoised cell re-renders only for its own props.
  const latest = useRef(props);
  useEffect(() => {
    latest.current = props;
  });
  const pick = useCallback((id: string) => latest.current.onValueChange(id), []);
  const focusOption = useCallback((id: string, name: string) => {
    latest.current.onActiveChange(id);
    setHint(name);
  }, []);
  const clearHint = useCallback(() => setHint(null), []);

  const ready = load.status === "ready";
  const matches = useMemo(
    () => (load.status === "ready" ? searchGameIcons(load.icons, query, text.names) : []),
    [load, query, text.names],
  );
  const shown = useMemo(() => filterByCategory(matches, category), [matches, category]);
  const shownIds = useMemo(() => shown.map((entry) => entry.id), [shown]);
  const counts = useMemo(() => countByCategory(matches), [matches]);
  const searching = query.trim() !== "";
  const tabStop = resolveActiveIcon(shownIds, activeId, value);

  // The chosen icon starts in view, wherever it sits in the grid.
  useEffect(() => {
    if (!ready) return;
    listRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [ready]);

  // A new search or category starts at the top and drops the name of the cell it replaced.
  const lastView = useRef(`${query}|${category}`);
  useEffect(() => {
    const view = `${query}|${category}`;
    if (view === lastView.current) return;
    lastView.current = view;
    setHint(null);
    if (listRef.current !== null) listRef.current.scrollTop = 0;
  }, [query, category]);

  const chosen = value !== null && load.status === "ready" ? gameIconDef(load.icons, value) : null;
  const caption = hint ?? (chosen !== null && value !== null
    ? iconDisplayName(value, chosen, text.names)
    : ready ? text.resultCount(shown.length) : "");

  function onSearchKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key !== "ArrowDown" || isAppShortcutChord(event)) return;
    const stop = listRef.current?.querySelector<HTMLElement>('[tabindex="0"]');
    if (stop === null || stop === undefined) return;
    event.preventDefault();
    stop.focus();
  }

  function onGridKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const wholeGrid =
      event.ctrlKey &&
      !event.altKey &&
      !event.metaKey &&
      (event.key === "Home" || event.key === "End");
    if (isAppShortcutChord(event) && !wholeGrid) return;
    const list = listRef.current;
    const from = (event.target as HTMLElement).closest<HTMLElement>('[role="option"]');
    if (list === null || from === null) return;
    const index = shownIds.indexOf(from.dataset.value ?? "");
    const next = gridMove(index, event.key, gridShape(list, shownIds.length), wholeGrid);
    if (next === null) return;
    event.preventDefault();
    (list.children[next] as HTMLElement | undefined)?.focus();
  }

  let body: ReactNode;
  if (load.status === "loading") {
    body = (
      <div data-scope="icon-picker" data-part="status" className="hub-has-scope hub-scope-icon-picker hub-has-part hub-part-status">
        <HubSpinner size={24} label={text.loading} />
      </div>
    );
  } else if (load.status === "failed") {
    body = <HubEmptyState kind="error" size="inline" description={text.failed} />;
  } else if (shown.length === 0) {
    body = <HubEmptyState kind="no-results" size="inline" description={text.empty} />;
  } else {
    body = (
      <div
        ref={listRef}
        role="listbox"
        aria-label={label ?? text.label}
        data-scope="icon-picker"
        data-part="grid"
        onKeyDown={onGridKeyDown}
        onPointerLeave={clearHint} className="hub-has-scope hub-scope-icon-picker hub-has-part hub-part-grid"
      >
        {shown.map((entry) => (
          <IconOption
            key={entry.id}
            id={entry.id}
            def={entry.def}
            displayName={iconDisplayName(entry.id, entry.def, text.names)}
            selected={entry.id === value}
            tabStop={entry.id === tabStop}
            onPick={pick}
            onFocusOption={focusOption}
            onHint={setHint}
            onBlurOption={clearHint}
          />
        ))}
      </div>
    );
  }

  return (
    <div
      className={anatomyClass("icon-picker", "root", ["hub-icon-picker", className].filter(Boolean).join(" "))}
      data-scope="icon-picker"
      data-part="root"
      data-state={load.status}
    >
      <div data-scope="icon-picker" data-part="bar" className="hub-has-scope hub-scope-icon-picker hub-has-part hub-part-bar">
        <div data-scope="icon-picker" data-part="search" onKeyDown={onSearchKeyDown} className="hub-has-scope hub-scope-icon-picker hub-has-part hub-part-search">
          <HubSearchField
            value={query}
            onValueChange={props.onQueryChange}
            clearLabel={text.clearSearch}
            label={text.searchLabel}
            placeholder={text.searchPlaceholder}
            resultCountLabel={ready ? text.resultCount(shown.length) : undefined}
          />
        </div>
        {allowNone && (
          <HubButton
            variant="ghost"
            size="sm"
            icon={<Ban size={16} aria-hidden="true" />}
            pressed={value === null}
            onClick={() => props.onValueChange(null)}
          >
            {text.none}
          </HubButton>
        )}
      </div>
      <CategoryTabs
        load={load}
        text={text}
        category={category}
        counts={counts}
        searching={searching}
        panelId={panelId}
        onCategoryChange={props.onCategoryChange}
        onHint={setHint}
        onClearHint={clearHint}
      />
      <div
        role="tabpanel"
        id={panelId}
        aria-labelledby={categoryTabId(panelId, category)}
        data-scope="icon-picker"
        data-part="panel" className="hub-has-scope hub-scope-icon-picker hub-has-part hub-part-panel"
      >
        {body}
      </div>
      <p data-scope="icon-picker" data-part="caption" data-type="caption" className="hub-has-scope hub-scope-icon-picker hub-has-part hub-part-caption">
        {caption}
      </p>
    </div>
  );
}

/** The grid's live geometry: how many cells fit in a row, and how many rows a page is. */
function gridShape(list: HTMLElement, count: number): GridShape {
  const tracks = getComputedStyle(list).gridTemplateColumns.split(" ");
  const cell = list.firstElementChild as HTMLElement | null;
  const rows = cell === null || cell.offsetHeight === 0 ? 1 : list.clientHeight / cell.offsetHeight;
  return {
    count,
    columns: Math.max(1, tracks.filter((track) => track !== "").length),
    pageRows: Math.max(1, Math.floor(rows) - 1),
  };
}
