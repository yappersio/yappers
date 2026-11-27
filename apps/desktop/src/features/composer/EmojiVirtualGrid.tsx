import { defaultRangeExtractor, useVirtualizer, type Range } from "@tanstack/react-virtual";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";

import { EMOJI_COLUMNS } from "./emojiModel";
import { EmojiGlyph } from "../../shared/ui/EmojiGlyph";
import { isImeKey } from "../../shared/ui/composite/sendMorphModel";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

const ROW_HEIGHT = 42;
const VIEWPORT_HEIGHT = 252;

export interface EmojiGridItem {
  key: string;
  char: string;
  label: string;
  baseChar?: string;
  hasVariants?: boolean;
}

export type EmojiGridMove = { kind: "cell"; index: number } | { kind: "search" };

/** Arrow movement preserves the column in a shorter final row and never leaves a missing cell. */
export function emojiGridMove(index: number, count: number, key: string, columns: number = EMOJI_COLUMNS): EmojiGridMove | null {
  if (count === 0 || index < 0 || index >= count) return null;
  let next = index;
  switch (key) {
    case "ArrowRight": if (index === count - 1) return null; next = index + 1; break;
    case "ArrowLeft": if (index === 0) return null; next = index - 1; break;
    case "ArrowUp": if (index < columns) return { kind: "search" }; next = index - columns; break;
    case "ArrowDown": {
      if (Math.floor(index / columns) === Math.floor((count - 1) / columns)) return null;
      next = Math.min(index + columns, count - 1);
      break;
    }
    case "Home": next = 0; break;
    case "End": next = count - 1; break;
    default: return null;
  }
  return { kind: "cell", index: next };
}

/** A fixed-row grid: only the visible window and one keyboard target row stay mounted. */
export function EmojiVirtualGrid({ items, label, initialKey, focusRequest, onFocusDelivered,
  onPick, onInspect, onVariants, onFocusSearch,
}: { items: readonly EmojiGridItem[]; label: string; initialKey?: string;
  focusRequest?: { key: string; serial: number } | null; onFocusDelivered?(): void;
  onPick(item: EmojiGridItem): void; onInspect?(item: EmojiGridItem): void;
  onVariants?(item: EmojiGridItem): void; onFocusSearch(): void }) {
  const scroll = useRef<HTMLDivElement | null>(null);
  const mobile = isMobileRuntime();
  const [rowHeight, setRowHeight] = useState(ROW_HEIGHT);
  const [columns, setColumns] = useState(EMOJI_COLUMNS);
  // The rows mount one frame after the grid (#139): the popover is positioned and painted first,
  // so neither its placement nor the virtualizer's first measurement waits on a full grid. A
  // static render (server markup, no document) has no frame to wait for: it draws them at once.
  const [ready, setReady] = useState(() => typeof document === "undefined");
  useEffect(() => {
    const frame = requestAnimationFrame(() => setReady(true));
    return () => cancelAnimationFrame(frame);
  }, []);
  useLayoutEffect(() => {
    if (!mobile || !scroll.current) return;
    const measure = () => {
      const element = scroll.current!;
      const css = getComputedStyle(element);
      const cell = Number.parseFloat(css.getPropertyValue("--mobile-emoji-cell-size"));
      const gap = Number.parseFloat(css.getPropertyValue("--mobile-emoji-gap"));
      const rowGap = Number.parseFloat(css.getPropertyValue("--mobile-emoji-row-gap"));
      if (!(cell > 0) || !Number.isFinite(gap) || !Number.isFinite(rowGap)) return;
      setRowHeight(cell + rowGap);
      setColumns(Math.max(1, Math.min(EMOJI_COLUMNS, Math.floor((element.clientWidth + gap) / (cell + gap)))));
    };
    measure();
    const observer = new ResizeObserver(measure); observer.observe(scroll.current);
    return () => observer.disconnect();
  }, [mobile]);
  const cells = useRef(new Map<string, HTMLButtonElement>());
  const pendingFocus = useRef<string | null>(null);
  const delivered = useRef<number | null>(null);
  const [requested, setRequested] = useState(() => ({ key: initialKey ?? items[0]?.key ?? "",
    index: Math.max(0, items.findIndex((item) => item.key === initialKey)) }));
  const activeIndex = useMemo(() => {
    const found = items.findIndex((item) => item.key === requested.key);
    return found < 0 ? Math.min(requested.index, Math.max(0, items.length - 1)) : found;
  }, [items, requested]);
  const rows = Math.ceil(items.length / columns);
  const activeRow = Math.floor(activeIndex / columns);
  const rangeExtractor = useCallback((range: Range) => {
    const window = defaultRangeExtractor(range);
    return activeRow < rows && !window.includes(activeRow)
      ? [...window, activeRow].sort((left, right) => left - right) : window;
  }, [activeRow, rows]);
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: rows,
    getScrollElement: () => (ready ? scroll.current : null),
    estimateSize: () => rowHeight,
    getItemKey: (index) => items[index * columns]?.key ?? index,
    initialRect: { width: 336, height: VIEWPORT_HEIGHT },
    initialOffset: Math.floor(Math.max(0, items.findIndex((item) => item.key === initialKey)) / columns) * rowHeight,
    overscan: 2,
    rangeExtractor,
  });

  const focusCell = (index: number) => {
    const item = items[index];
    if (item === undefined) return;
    pendingFocus.current = item.key;
    setRequested({ key: item.key, index });
    virtualizer.scrollToIndex(Math.floor(index / columns), { align: "auto", behavior: "auto" });
    const element = cells.current.get(item.key);
    if (element !== undefined) {
      pendingFocus.current = null; element.focus({ preventScroll: true }); onFocusDelivered?.();
    }
  };

  useLayoutEffect(() => {
    if (focusRequest == null || delivered.current === focusRequest.serial) return;
    const index = items.findIndex((item) => item.key === focusRequest.key);
    if (index < 0) { onFocusDelivered?.(); return; }
    delivered.current = focusRequest.serial;
    focusCell(index);
  }, [focusRequest, items]);

  function onKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number, item: EmojiGridItem) {
    if (isImeKey(event.nativeEvent) || event.ctrlKey || event.altKey || event.metaKey) return;
    if ((event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) && item.hasVariants && onVariants) {
      event.preventDefault(); onVariants(item); return;
    }
    const move = emojiGridMove(index, items.length, event.key, columns);
    if (move === null) return;
    event.preventDefault();
    if (move.kind === "search") onFocusSearch(); else focusCell(move.index);
  }

  return <div ref={scroll} data-scope="emoji-picker" data-part="scroll" role="grid"
    aria-label={label} aria-rowcount={rows} aria-colcount={columns}
    className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-scroll"
  >
    <div data-scope="emoji-picker" data-part="virtual-space"
      style={{ blockSize: virtualizer.getTotalSize() }}
      className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-virtual-space"
    >
      {ready && virtualizer.getVirtualItems().map((row) => <div key={row.key} role="row"
        aria-rowindex={row.index + 1} data-scope="emoji-picker" data-part="row"
        style={{ blockSize: row.size, transform: `translateY(${row.start}px)`, gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }}
        className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-row"
      >
        {items.slice(row.index * columns, (row.index + 1) * columns).map((item, column) => {
          const index = row.index * columns + column;
          return <div key={item.key} role="gridcell" aria-colindex={column + 1}
            data-scope="emoji-picker" data-part="cell"
            className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-cell"
          >
            <button type="button" ref={(element) => {
              if (element === null) cells.current.delete(item.key);
              else {
                cells.current.set(item.key, element);
                if (pendingFocus.current === item.key) {
                  pendingFocus.current = null; element.focus({ preventScroll: true }); onFocusDelivered?.();
                }
              }
            }} data-scope="emoji-picker" data-part="emoji" data-emoji={item.char}
              tabIndex={index === activeIndex ? 0 : -1} aria-label={item.label}
              onFocus={() => { setRequested({ key: item.key, index }); onInspect?.(item); }}
              onPointerEnter={() => onInspect?.(item)} onClick={() => onPick(item)}
              onKeyDown={(event) => onKeyDown(event, index, item)}
              onContextMenu={(event) => {
                if (item.hasVariants && onVariants) { event.preventDefault(); onVariants(item); }
              }}
              className="hub-has-scope hub-scope-emoji-picker hub-has-part hub-part-emoji"
            >
              <span aria-hidden="true"><EmojiGlyph char={item.char} /></span>
            </button>
          </div>;
        })}
      </div>)}
    </div>
  </div>;
}
