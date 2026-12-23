import { anatomyProps } from "../../../shared/ui/anatomy";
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
// More Spaces than fit scroll (decision 2026-09-29): the places are one
// scroller (useSwitcherScroller: the wheel scrolls a row sideways, the edges
// fade where there is more, the current Space scrolls into view), and
// `create` and `join` sit after it, pinned, so they never scroll away.

import { Link2, Plus, RotateCcw } from "lucide-react";
import { memo, useLayoutEffect, useMemo, useRef } from "react";

import { ScopedSpaceAvatar } from "../../../features/scopedSpaces/ScopedSpaceAvatar";
import { SpaceMirrorBadge } from "../../../features/scopedSpaces/SpaceMirrorBadge";
import { useMirrorSpaces } from "../../../features/scopedSpaces/mirrorSpacesStore";
import { FolderArtGlyph, folderTintStyle } from "../../../features/dock/FolderArt";
import { useI18n } from "../../../i18n/I18nProvider";
import { useDecor, type SpaceSwitcherProps } from "../../../shared/theme/decorSlots";
import { SpaceHover } from "../SpaceHover";
import { HubBadge } from "../../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../../../shared/ui/primitive/HubSkeleton";
import { HubTooltip } from "../../../shared/ui/primitive/HubTooltip";
import { useSwitcherItem } from "../useSwitcherItem";
import { switcherSections, useSwitcherScroller } from "../useSwitcherScroller";

import { appliedAppearanceStore } from "../../../shared/theme/applyAppearance";
import { getThemePack } from "../../../shared/theme/packRegistry";
import { switcherSpaceOrder, type SwitcherSpaceItem } from "../switcherModel";

const SKELETON_ITEMS = 4;

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

// Only visual facts invalidate the tile; the button keeps the host's fresh bindings.
const SpaceTile = memo(function SpaceTile({ spaceId, name, code, unread, voiceLive, avatar, mirrored }:
  Pick<SwitcherSpaceItem, "spaceId" | "name" | "code" | "unread" | "voiceLive" | "avatar"> & {
    mirrored: boolean;
  }) {
  const Mark = useDecor("SpaceMark");
  return <>
    <span {...anatomyProps("span", { "data-scope": "switcher", "data-part": "thumb-frame",
      "aria-hidden": true })}>
      <span {...anatomyProps("span", { "data-scope": "switcher", "data-part": "thumb" })}>
        <Mark spaceId={spaceId}>
          {avatar !== null ? <ScopedSpaceAvatar spaceId={spaceId} name={name}
            avatar={avatar} size="lg" /> :
            <span {...anatomyProps("span", { "data-scope": "switcher", "data-part": "code",
              "data-type": "badge", "data-long": code.length > 2 ? "" : undefined,
              "data-user-text": "" })}>{code}</span>}
        </Mark>
      </span>
      <SpaceMirrorBadge mirrored={mirrored} />
      {unread !== null && unread > 0 &&
        <span {...anatomyProps("span", { "data-scope": "switcher", "data-part": "badge",
          "data-kind": "unread" })}>
          <HubBadge kind="attention" emphasis="solid" size="xs" value={unread}
            format={formatCount} />
        </span>}
      {voiceLive === true && <span {...anatomyProps("span", {
        "data-scope": "switcher", "data-part": "voice" })} />}
    </span>
    <span {...anatomyProps("span", { "data-scope": "switcher", "data-part": "label",
      "data-type": "nav-item", "data-truncate": "", "data-user-text": "" })}>{name}</span>
  </>;
});

function SwitcherEntry({ props, index, mirrored }: {
  props: SpaceSwitcherProps; index: number; mirrored: boolean;
}) {
  const bindings = useSwitcherItem(props, index);
  const Peek = useDecor("SpacePeek");
  const item = props.items[index];
  switch (item.kind) {
    case "space": {
      const button = (
        <button type="button" {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
...(bindings)
})}>
          <SpaceTile spaceId={item.spaceId} name={item.name} code={item.code}
            unread={item.unread} voiceLive={item.voiceLive}
            avatar={item.avatar} mirrored={mirrored} />
        </button>
      );
      return (
        <SpaceHover item={item}
          label={item.name}
          size="sm"
          placement={props.orientation === "vertical" ? "right-start" : "bottom-start"}
          content={<Peek item={item} anchor={null} />}
        >
          {button}
        </SpaceHover>
      );
    }
    case "group":
      return (
        <HubTooltip content={item.label}>
          <button type="button" {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
"data-folder": "",
"style": folderTintStyle(item.folderId),
...(bindings)
})}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb-frame">
              <span data-scope="switcher" data-part="thumb" data-glyph="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb">
                <FolderArtGlyph accountId={props.accountId} folderId={item.folderId} size={16} spaces={item.children} />
              </span>
              {item.unread !== null && item.unread > 0 && (
                <span data-scope="switcher" data-part="badge" data-kind="group" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-badge">
                  <HubBadge kind="count" emphasis="solid" size="xs" value={item.unread} format={formatCount} />
                </span>
              )}
            </span>
            <span data-scope="switcher" data-part="label" data-type="nav-item" data-truncate="" data-user-text="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-label">
              {item.label}
            </span>
          </button>
        </HubTooltip>
      );
    case "create":
    case "join":
      return (
        <HubTooltip content={bindings["aria-label"]}
          disabled={item.kind === "create" && props.firstRunHint === "spaces"}>
          <button type="button" {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
"data-action": "",
...(bindings)
})}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb-frame">
              <span data-scope="switcher" data-part="thumb" data-glyph="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb">
                {item.kind === "create" ? <Plus size={16} /> : <Link2 size={16} />}
              </span>
            </span>
          </button>
        </HubTooltip>
      );
  }
}

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const Marks = useDecor("SpaceMarks");
  const ids = useMemo(() => switcherSpaceOrder(props.items).map(item => item.spaceId),
    [props.items]);
  const list = useRef<HTMLUListElement>(null);
  const { items, currentId, orientation, status } = props;
  const { places, actions } = switcherSections(items);
  const mirror = useMirrorSpaces();
  const wholeItems = getThemePack(appliedAppearanceStore.getState().effective.experience)
    .headerDockPriority === "names";
  useSwitcherScroller(list, { orientation, currentId });
  useLayoutEffect(() => {
    const scroller = list.current;
    if (!wholeItems || !scroller) return;
    // The observer supplies clipping geometry when an entry crosses the edge,
    // without reading every tile during a smooth scroll to the new Space.
    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        entry.target.toggleAttribute("data-partial",
          entry.intersectionRect.width + 0.5 < entry.boundingClientRect.width);
      }
    }, { root: scroller, threshold: [0, 1] });
    for (const node of scroller.children) observer.observe(node);
    return () => observer.disconnect();
  }, [items, wholeItems, status]);

  return (
    <Marks accountId={props.accountId} ids={ids}>
      <ul
        ref={list}
        data-scope="switcher"
        data-part="list"
        data-orientation={orientation}
        data-status={status}
        data-scroller="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-list"
      >
        {status === "loading" &&
          Array.from({ length: SKELETON_ITEMS }, (_, index) => (
            <li key={`skeleton-${index}`} data-scope="switcher" data-part="entry" data-kind="skeleton" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
              <HubSkeleton shape="rect" width="short" />
            </li>
          ))}
        {status === "error" && (
          <li data-scope="switcher" data-part="entry" data-kind="error" role="alert" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
            <span data-scope="switcher" data-part="error" data-type="caption" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-error">
              {messages.scopedSpaces.errorMessage(props.errorCode ?? null)}
            </span>
            <HubButton size="xs" variant="ghost" icon={<RotateCcw size={14} aria-hidden="true" />} onClick={props.onRetry}>
              {messages.shell.switcher.retry}
            </HubButton>
          </li>
        )}
        {places.map((index) => (
          <li key={items[index].id} data-scope="switcher" data-part="entry" data-kind={items[index].kind} data-index={index} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
            <SwitcherEntry props={props} index={index}
              mirrored={items[index].kind === "space" && mirror.spaces.has(items[index].spaceId)} />
          </li>
        ))}
      </ul>
      {actions.length > 0 && (
        <ul data-scope="switcher" data-part="actions" data-orientation={orientation} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-actions">
          {actions.map((index) => (
            <li key={items[index].id} data-scope="switcher" data-part="entry" data-kind={items[index].kind} data-index={index} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
              <SwitcherEntry props={props} index={index}
                mirrored={items[index].kind === "space" && mirror.spaces.has(items[index].spaceId)} />
            </li>
          ))}
        </ul>
      )}
    </Marks>
  );
}
