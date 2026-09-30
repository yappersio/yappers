// The emoji picker (test round 1, B4): a button beside the composer's input opens a popover (the
// look's own popover surface) with a search field, the recently used emoji and the whole set in
// rows of eight. Search matches English and Turkish names. The keys: the search field takes the
// focus first, Enter in it picks the first result, Down goes into the grid; the arrows, Home and End
// move between emoji (Up from the first row goes back to the search), Enter or Space picks, and
// Escape closes the popover. A pick writes the emoji into the draft, moves it to the front of the
// recents (kept on this device) and closes the picker; the owner returns focus to the input.

import { Smile } from "lucide-react";
import { useId, useMemo, useRef, useState, type KeyboardEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";

import type { EmojiEntry } from "./emojiData";
import {
  EMOJI_COLUMNS,
  emojiName,
  moveEmojiFocus,
  pushRecentEmoji,
  readRecentEmoji,
  recentEmojiEntries,
  searchEmoji,
  writeRecentEmoji,
  type EmojiCell,
} from "./emojiModel";

export interface EmojiPickerProps {
  /** An emoji was picked; the picker has closed. */
  onPick(emoji: string): void;
  disabled?: boolean;
  onOpenChange?(open: boolean): void;
  /** `false`: a static specimen (galleries, markup tests), rendered in place; with `defaultOpen`, open. */
  portal?: boolean;
  defaultOpen?: boolean;
}

export function EmojiPicker({
  onPick,
  disabled = false,
  onOpenChange,
  portal = true,
  defaultOpen = false,
}: EmojiPickerProps) {
  const { messages } = useI18n();
  const text = messages.composer;
  return (
    <HubPopover
      label={text.emojiPickerLabel}
      size="md"
      disabled={disabled}
      portal={portal}
      defaultOpen={defaultOpen}
      onOpenChange={onOpenChange}
      trigger={{
        render: (props) => (
          <button
            {...props}
            className="hub-icon-button hub-icon-button-md"
            data-scope="icon-button"
            data-part="root"
            data-size="md"
            data-tone="neutral"
            data-action="emoji"
            aria-label={text.emojiButton}
          >
            <span data-scope="icon-button" data-part="icon" aria-hidden="true">
              <Smile />
            </span>
          </button>
        ),
      }}
      renderContent={({ close }) => (
        <EmojiPickerBody
          onPick={(emoji) => {
            close({ focus: "preserve" });
            onPick(emoji);
          }}
        />
      )}
    />
  );
}

function EmojiPickerBody({ onPick }: { onPick(emoji: string): void }) {
  const { locale, messages } = useI18n();
  const text = messages.composer;
  const [query, setQuery] = useState("");
  const [recents] = useState(readRecentEmoji);
  const searching = query.trim().length > 0;
  const found = useMemo(() => searchEmoji(query), [query]);
  const recentEntries = useMemo(() => recentEmojiEntries(recents), [recents]);
  // While searching there is one list of results; otherwise the recents first, then the whole set.
  const sections = useMemo<readonly EmojiEntry[][]>(
    () => (searching || recentEntries.length === 0 ? [found] : [recentEntries, found]),
    [found, recentEntries, searching],
  );
  const sizes = useMemo(() => sections.map((section) => section.length), [sections]);
  const cells = useRef(new Map<string, HTMLButtonElement>());
  const root = useRef<HTMLDivElement | null>(null);
  const resultsId = useId();
  // The cell the Tab stop is on: the first, until an arrow key moves it.
  const [stop, setStop] = useState<EmojiCell>({ section: 0, index: 0 });

  function pick(entry: EmojiEntry) {
    writeRecentEmoji(pushRecentEmoji(recents, entry.char));
    onPick(entry.char);
  }

  function focusCell(cell: EmojiCell) {
    setStop(cell);
    cells.current.get(`${cell.section}:${cell.index}`)?.focus();
  }

  function focusSearch() {
    root.current?.querySelector<HTMLInputElement>('input[type="search"]')?.focus();
  }

  function onGridKeyDown(event: KeyboardEvent<HTMLElement>, cell: EmojiCell) {
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    const move = moveEmojiFocus(sizes, EMOJI_COLUMNS, cell, event.key);
    if (move === null) return;
    event.preventDefault();
    if (move.kind === "search") focusSearch();
    else focusCell(move.cell);
  }

  function onSearchKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    if (event.key === "ArrowDown") {
      const first = sizes.findIndex((count) => count > 0);
      if (first === -1) return;
      event.preventDefault();
      focusCell({ section: first, index: 0 });
    } else if (event.key === "Enter") {
      // Enter in the search field would submit the composer's form, and picks the first result.
      event.preventDefault();
      const first = found[0];
      if (first !== undefined) pick(first);
    }
  }

  const labels = sections.length === 2 ? [text.emojiRecent, text.emojiAll] : [null];
  return (
    <div ref={root} data-scope="emoji-picker" data-part="root">
      <div data-scope="emoji-picker" data-part="search" onKeyDown={onSearchKeyDown}>
        <HubSearchField
          value={query}
          onValueChange={(next) => {
            setQuery(next);
            setStop({ section: 0, index: 0 });
          }}
          clearLabel={text.emojiClearSearch}
          label={text.emojiSearchLabel}
          placeholder={text.emojiSearchPlaceholder}
          aria-describedby={resultsId}
        />
      </div>
      <span id={resultsId} data-scope="emoji-picker" data-part="results" role="status" aria-live="polite">
        {searching ? (found.length === 0 ? text.emojiNone : text.emojiResults(found.length)) : ""}
      </span>
      <div data-scope="emoji-picker" data-part="scroll">
        {searching && found.length === 0 ? (
          <p data-scope="emoji-picker" data-part="empty" data-type="caption">
            {text.emojiNone}
          </p>
        ) : (
          sections.map((section, sectionIndex) => (
            <div
              key={sectionIndex}
              role="group"
              aria-label={labels[sectionIndex] ?? text.emojiAll}
              data-scope="emoji-picker"
              data-part="section"
            >
              {labels[sectionIndex] !== null && labels[sectionIndex] !== undefined && (
                <span data-scope="emoji-picker" data-part="section-label" data-type="meta" aria-hidden="true">
                  {labels[sectionIndex]}
                </span>
              )}
              <div data-scope="emoji-picker" data-part="grid">
                {section.map((entry, index) => {
                  const cell = { section: sectionIndex, index };
                  return (
                    <button
                      key={entry.char}
                      ref={(element) => {
                        const key = `${sectionIndex}:${index}`;
                        if (element === null) cells.current.delete(key);
                        else cells.current.set(key, element);
                      }}
                      type="button"
                      data-scope="emoji-picker"
                      data-part="emoji"
                      tabIndex={stop.section === sectionIndex && stop.index === index ? 0 : -1}
                      aria-label={text.pickEmoji(emojiName(entry, locale))}
                      onFocus={() => setStop(cell)}
                      onKeyDown={(event) => onGridKeyDown(event, cell)}
                      onClick={() => pick(entry)}
                    >
                      <span aria-hidden="true">{entry.char}</span>
                    </button>
                  );
                })}
              </div>
            </div>
          ))
        )}
      </div>
    </div>
  );
}
