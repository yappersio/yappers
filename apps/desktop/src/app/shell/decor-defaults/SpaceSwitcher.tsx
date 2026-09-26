// Default switcher (design-system 2.7, 9.5): a row (or column) of items in
// the switcher's order. Every item is one focusable element carrying the
// host's bindings through `useSwitcherItem`, so keys, activation, the context
// menu and portal preparation behave identically in every skin. Spaces show
// their avatar or code tile, the unread total when it is known and the live
// voice dot; a group shows its count. Counts and the voice dot hang on the
// tile's corners, outside the flow: every item reserves the same room for
// them, so an item's width never depends on its data and a count arriving
// or growing moves nothing.
//
// Only whole items show. The row measures what fits (the current Space
// always does, and the "More" item takes the end whenever something does
// not), hides the rest from layout and keys, and reports them to the host,
// whose "More" menu lists them. Nothing scrolls and nothing is cut.

import { Folder, Laptop, Link2, MoreHorizontal, Plus, RotateCcw } from "lucide-react";
import { useLayoutEffect, useRef } from "react";

import { ScopedSpaceAvatar } from "../../../features/scopedSpaces/ScopedSpaceAvatar";
import { useI18n } from "../../../i18n/I18nProvider";
import { useDecor, type SpaceSwitcherProps } from "../../../shared/theme/decorSlots";
import { userTextLang } from "../../../shared/theme/userTextLang";
import { HubHoverCard } from "../../../shared/ui/overlay/HubHoverCard";
import { HubAvatar } from "../../../shared/ui/primitive/HubAvatar";
import { HubBadge } from "../../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../../../shared/ui/primitive/HubSkeleton";
import { HubTooltip } from "../../../shared/ui/primitive/HubTooltip";
import { shortId } from "../../../shared/format/shortId";
import { useSwitcherItem } from "../useSwitcherItem";

const SKELETON_ITEMS = 4;

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

/**
 * Which items fit along `available` (pure): a prefix of the row in order,
 * plus the current item wherever it sits, and room for "More" (`more`)
 * whenever anything is left out. Returns the indices left out.
 */
export function overflowingItems(
  sizes: readonly number[],
  gap: number,
  available: number,
  more: number,
  current: number,
): number[] {
  const all = sizes.reduce((sum, size) => sum + size, 0) + gap * Math.max(sizes.length - 1, 0);
  if (all <= available) return [];
  let used = more + (current >= 0 ? (sizes[current] ?? 0) + gap : 0);
  const hidden: number[] = [];
  let full = false;
  sizes.forEach((size, index) => {
    if (index === current) return;
    if (!full && used + size + gap <= available) used += size + gap;
    else {
      full = true;
      hidden.push(index);
    }
  });
  return hidden;
}

function SwitcherEntry({ props, index }: { props: SpaceSwitcherProps; index: number }) {
  const { messages } = useI18n();
  const bindings = useSwitcherItem(props, index);
  const Peek = useDecor("SpacePeek");
  const item = props.items[index];

  switch (item.kind) {
    case "space": {
      const button = (
        <button type="button" data-scope="switcher" data-part="item" {...bindings}>
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
            <span data-scope="switcher" data-part="thumb">
              {item.avatar !== null && item.avatar.available ? (
                <ScopedSpaceAvatar spaceId={item.spaceId} name={item.name} avatar={item.avatar} size="compact" />
              ) : (
                <span
                  data-scope="switcher"
                  data-part="code"
                  data-type="badge"
                  data-long={item.code.length > 2 ? "" : undefined}
                  lang={userTextLang(item.name)}
                >
                  {item.code}
                </span>
              )}
            </span>
            {item.unread !== null && item.unread > 0 && (
              <span data-scope="switcher" data-part="badge" data-kind="unread">
                <HubBadge kind="attention" emphasis="solid" size="xs" value={item.unread} format={formatCount} />
              </span>
            )}
            {item.voiceLive === true && <span data-scope="switcher" data-part="voice" />}
          </span>
          <span data-scope="switcher" data-part="label" data-type="nav-item" data-truncate="" lang={userTextLang(item.name)}>
            {item.name}
          </span>
        </button>
      );
      return (
        <HubHoverCard label={item.name} size="sm" content={<Peek item={item} anchor={null} />}>
          {button}
        </HubHoverCard>
      );
    }
    case "person": {
      const name = item.name ?? shortId(item.accountId);
      return (
        <HubTooltip content={name}>
          <button type="button" data-scope="switcher" data-part="item" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              <span data-scope="switcher" data-part="thumb">
                <HubAvatar seed={item.accountId} name={name} size="sm" />
              </span>
            </span>
            <span data-scope="switcher" data-part="label" data-type="nav-item" data-truncate="" lang={userTextLang(name)}>
              {name}
            </span>
          </button>
        </HubTooltip>
      );
    }
    case "device":
      return (
        <HubTooltip content={bindings["aria-label"]}>
          <button type="button" data-scope="switcher" data-part="item" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              <span data-scope="switcher" data-part="thumb" data-glyph="">
                <Laptop size={16} />
              </span>
            </span>
            <span data-scope="switcher" data-part="label" data-type="nav-item" data-truncate="">
              {item.isLocal ? messages.shell.identity.thisDevice : shortId(item.deviceId)}
            </span>
          </button>
        </HubTooltip>
      );
    case "group":
      return (
        <HubTooltip content={item.label}>
          <button type="button" data-scope="switcher" data-part="item" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              <span data-scope="switcher" data-part="thumb" data-glyph="">
                <Folder size={16} />
              </span>
              <span data-scope="switcher" data-part="badge" data-kind="group">
                <HubBadge kind="count" emphasis="solid" size="xs" value={item.children.length} format={formatCount} />
              </span>
            </span>
            <span data-scope="switcher" data-part="label" data-type="nav-item" data-truncate="" lang={userTextLang(item.label)}>
              {item.label}
            </span>
          </button>
        </HubTooltip>
      );
    case "create":
    case "join":
      return (
        <HubTooltip content={bindings["aria-label"]}>
          <button type="button" data-scope="switcher" data-part="item" data-action="" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              <span data-scope="switcher" data-part="thumb" data-glyph="">
                {item.kind === "create" ? <Plus size={16} /> : <Link2 size={16} />}
              </span>
            </span>
          </button>
        </HubTooltip>
      );
  }
}

function MoreEntry({ props }: { props: SpaceSwitcherProps }) {
  const bindings = props.moreProps();
  const count = props.hidden.size;
  const attention = [...props.hidden].some((index) => {
    const item = props.items[index];
    return item?.kind === "space" && item.unread !== null && item.unread > 0;
  });
  return (
    <HubTooltip content={bindings["aria-label"]}>
      <button type="button" data-scope="switcher" data-part="item" data-action="" {...bindings}>
        <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
          <span data-scope="switcher" data-part="thumb" data-glyph="">
            {count > 0 ? (
              <span data-scope="switcher" data-part="code" data-type="badge" data-long="">
                +{formatCount(count)}
              </span>
            ) : (
              <MoreHorizontal size={16} />
            )}
          </span>
          {attention && (
            <span data-scope="switcher" data-part="badge" data-kind="dot">
              <HubBadge kind="dot" />
            </span>
          )}
        </span>
      </button>
    </HubTooltip>
  );
}

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const { items, currentId, orientation, status, hidden, onOverflow } = props;
  const currentIndex = currentId === null ? -1 : items.findIndex((item) => item.id === currentId);

  // Measure what fits whenever the row, its items, the current item or the
  // list's state change (observed, never per frame). Hidden entries keep
  // their size out of flow, so every width is known without showing them;
  // the skeleton and error entries keep their room first.
  const layout = useRef({ currentIndex, onOverflow, orientation });
  layout.current = { currentIndex, onOverflow, orientation };
  useLayoutEffect(() => {
    const element = list.current;
    if (element === null) return undefined;
    const measure = () => {
      const { currentIndex: current, onOverflow: report, orientation: axis } = layout.current;
      const vertical = axis === "vertical";
      const size = (entry: HTMLElement) => (vertical ? entry.offsetHeight : entry.offsetWidth);
      const entries = [...element.querySelectorAll<HTMLElement>(':scope > [data-part="entry"][data-index]')];
      const fixed = [...element.querySelectorAll<HTMLElement>(':scope > [data-part="entry"]:is([data-kind="skeleton"], [data-kind="error"])')];
      const style = getComputedStyle(element);
      const gap = Number.parseFloat(vertical ? style.rowGap : style.columnGap) || 0;
      const padding = vertical
        ? Number.parseFloat(style.paddingTop) + Number.parseFloat(style.paddingBottom)
        : Number.parseFloat(style.paddingLeft) + Number.parseFloat(style.paddingRight);
      const taken = fixed.reduce((sum, entry) => sum + size(entry) + gap, 0);
      const available = (vertical ? element.clientHeight : element.clientWidth) - padding - taken;
      const more = element.querySelector<HTMLElement>(':scope > [data-part="entry"][data-kind="more"]');
      report(
        overflowingItems(entries.map(size), gap, available, (more === null ? 0 : size(more)) + gap, current),
      );
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    for (const entry of element.children) observer.observe(entry);
    return () => observer.disconnect();
  }, [items, currentIndex, orientation, status]);

  return (
    <ul
      ref={list}
      data-scope="switcher"
      data-part="list"
      data-orientation={orientation}
      data-status={status}
    >
      {status === "loading" &&
        Array.from({ length: SKELETON_ITEMS }, (_, index) => (
          <li key={`skeleton-${index}`} data-scope="switcher" data-part="entry" data-kind="skeleton" aria-hidden="true">
            <HubSkeleton shape="control" width="short" />
          </li>
        ))}
      {status === "error" && (
        <li data-scope="switcher" data-part="entry" data-kind="error" role="alert">
          <span data-scope="switcher" data-part="error" data-type="caption">
            {messages.shell.switcher.error}
          </span>
          <HubButton size="xs" variant="ghost" icon={<RotateCcw size={14} aria-hidden="true" />} onClick={props.onRetry}>
            {messages.shell.switcher.retry}
          </HubButton>
        </li>
      )}
      {items.map((item, index) => (
        <li
          key={item.id}
          data-scope="switcher"
          data-part="entry"
          data-kind={item.kind}
          data-index={index}
          data-overflow={hidden.has(index) ? "" : undefined}
          inert={hidden.has(index) || undefined}
        >
          <SwitcherEntry props={props} index={index} />
        </li>
      ))}
      <li
        data-scope="switcher"
        data-part="entry"
        data-kind="more"
        data-overflow={hidden.size === 0 ? "" : undefined}
        inert={hidden.size === 0 || undefined}
      >
        <MoreEntry props={props} />
      </li>
    </ul>
  );
}
