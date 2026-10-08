import { defaultRangeExtractor, useVirtualizer } from "@tanstack/react-virtual";
import { Children, isValidElement, useCallback, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import "./MobileMessageGroupBody.css";

/** The shared timeline windows groups. Bound a single prolific author's group as well. */
export function MobileMessageGroupBody({ children }: { children: ReactNode }) {
  const rows = useMemo(() => Children.toArray(children), [children]);
  return rows.length > 80 ? <WindowedBody rows={rows} /> : <>{children}</>;
}

function WindowedBody({ rows }: { rows: ReactNode[] }) {
  const body = useRef<HTMLDivElement>(null);
  const viewport = useRef<HTMLDivElement | null>(null);
  const [origin, setOrigin] = useState(0);
  const [focused, setFocused] = useState<string | number | bigint | null>(null);
  const reader = useRef<string | number | bigint | null>(null);
  const [editing, setEditing] = useState<ReadonlySet<string | number | bigint>>(new Set());
  const keyOf = useCallback((index: number) => {
    const row = rows[index];
    return isValidElement(row) && row.key !== null ? row.key : index;
  }, [rows]);
  const pinned = rows.flatMap((row, index) => {
    if (!isValidElement<{ editing?: boolean; highlighted?: boolean }>(row)) return [];
    const key = keyOf(index);
    return row.props.editing || row.props.highlighted || key === focused || key === reader.current || editing.has(key) ? [index] : [];
  });
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: rows.length,
    getScrollElement: () => viewport.current,
    getItemKey: keyOf,
    estimateSize: () => 40,
    overscan: 8,
    scrollMargin: origin,
    rangeExtractor: range => [...new Set([...defaultRangeExtractor(range), ...pinned])].sort((a, b) => a - b),
  });
  useLayoutEffect(() => {
    const element = body.current;
    const scroll = element?.closest<HTMLDivElement>('.hub-scope-timeline.hub-part-viewport') ?? null;
    viewport.current = scroll;
    if (!element || !scroll) return;
    const measureOrigin = () => {
      const offset = element.getBoundingClientRect().top - scroll.getBoundingClientRect().top + scroll.scrollTop;
      setOrigin(current => Math.abs(current - offset) > .5 ? offset : current);
    };
    measureOrigin();
    const observer = new ResizeObserver(measureOrigin);
    observer.observe(scroll);
    observer.observe(element);
    const list = element.closest('.hub-scope-timeline.hub-part-list');
    if (list) observer.observe(list);
    const rememberReader = () => {
      const top = scroll.getBoundingClientRect().top;
      const first = [...element.querySelectorAll<HTMLElement>('.mobile-message-measure')].find(row => row.getBoundingClientRect().bottom > top);
      reader.current = first ? keyOf(Number(first.dataset.index)) : null;
    };
    scroll.addEventListener('scroll', rememberReader, { passive: true });
    rememberReader();
    const mutations = new MutationObserver(() => {
      const keys = new Set([...element.querySelectorAll<HTMLElement>('[data-editing]')].map(row => keyOf(Number(row.closest<HTMLElement>('.mobile-message-measure')?.dataset.index))));
      setEditing(current => current.size === keys.size && [...keys].every(key => current.has(key)) ? current : keys);
    });
    mutations.observe(element, { subtree: true, attributes: true, attributeFilter: ['data-editing'] });
    return () => { observer.disconnect(); mutations.disconnect(); scroll.removeEventListener('scroll', rememberReader); viewport.current = null; };
  }, [keyOf]);
  // The parent owns whole-group anchoring; only changes above the reader inside this group adjust here.
  virtualizer.shouldAdjustScrollPositionOnItemSizeChange = (item, _delta, instance) => {
    const scroll = viewport.current;
    const element = body.current;
    if (!scroll || !element || scroll.scrollHeight - scroll.clientHeight - scroll.scrollTop < 4) return false;
    const frame = scroll.getBoundingClientRect();
    const box = element.getBoundingClientRect();
    return box.bottom > frame.top && box.top < frame.bottom && item.end <= (instance.scrollOffset ?? 0);
  };
  const visible = virtualizer.getVirtualItems();
  const nodes: ReactNode[] = [];
  let edge = 0;
  for (const item of visible) {
    const start = item.start - origin;
    if (start > edge) nodes.push(<div key={`gap-${item.key}`} className="mobile-message-spacer" aria-hidden="true" style={{ blockSize: start - edge }} />);
    nodes.push(<div key={item.key} data-index={item.index} ref={virtualizer.measureElement}
      className="mobile-message-measure" onFocusCapture={() => setFocused(item.key)}
      onBlurCapture={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setFocused(null); }}>
      {rows[item.index]}
    </div>);
    edge = item.end - origin;
  }
  const tail = virtualizer.getTotalSize() - edge;
  if (tail > 0) nodes.push(<div key="tail" className="mobile-message-spacer" aria-hidden="true" style={{ blockSize: tail }} />);
  return <div ref={body} className="mobile-message-body" data-mobile-message-count={rows.length}>{nodes}</div>;
}
