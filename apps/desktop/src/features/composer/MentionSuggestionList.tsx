// The @mention suggestion list (test round 1, T22): a listbox standing above the composer's input,
// one row per person (their picture, their name with the letters typed marked, and "Online" for
// someone who is), the one the keys are on highlighted. DOM focus stays in the input, which names the
// highlighted row (`aria-activedescendant`); a press on a row picks it without taking focus. It is
// the combobox surface the app's listboxes share (`data-scope="combobox"`), so every look dresses
// it as it dresses its other lists, and it portals into the floating layer and registers with the
// layer stack, so Escape and a press outside close it.

import { FloatingPortal } from "@floating-ui/react";
import { useLayoutEffect } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { matchRange } from "../../shared/ui/primitive/HubCombobox";
import { useLayer } from "../../shared/ui/overlay/layerStack";
import { useHubFloating } from "../../shared/ui/overlay/useHubFloating";
import { useLayerRoot } from "../../shared/ui/overlay/useLayerRoot";

import type { MentionCandidate } from "./mentionModel";

export interface MentionSuggestionListProps {
  /** The composer's bar: the list stands above it. */
  anchor: HTMLElement | null;
  open: boolean;
  items: readonly MentionCandidate[];
  /** The letters typed after the "@": the run of a name they match is marked. */
  query: string;
  /** The highlighted row. */
  activeIndex: number;
  /** The listbox's id: the input's `aria-controls`; the rows are `${id}-option-${index}`. */
  listId: string;
  onHover(index: number): void;
  onPick(candidate: MentionCandidate): void;
  /** Escape or a press outside closed the list. */
  onDismiss(): void;
  /** `false`: a static specimen (galleries, markup tests), rendered in place. */
  portal?: boolean;
}

export function MentionSuggestionList({
  anchor,
  open,
  items,
  query,
  activeIndex,
  listId,
  onHover,
  onPick,
  onDismiss,
  portal = true,
}: MentionSuggestionListProps) {
  const { messages } = useI18n();
  const text = messages.composer;
  const staticSpecimen = !portal;
  const root = useLayerRoot("floating");
  const floating = useHubFloating("combobox", {
    open: open && !staticSpecimen,
    placement: "top-start",
    onOpenChange: (next) => {
      if (!next) onDismiss();
    },
  });

  useLayoutEffect(() => {
    floating.refs.setReference(anchor);
  }, [anchor, floating.refs]);

  useLayer(open && !staticSpecimen, {
    kind: "combobox",
    element: () => floating.refs.floating.current,
    inside: (target) => anchor?.contains(target) ?? false,
    onDismiss: () => onDismiss(),
  });

  if (items.length === 0) return null;

  const list = (
    <div
      {...(staticSpecimen
        ? { "data-side": "top" as const, "data-align": "start" as const, "data-positioned": "" }
        : floating.positionerProps)}
      data-scope="combobox"
      data-part="positioner"
      data-variant="mention"
      data-static={staticSpecimen ? "" : undefined}
    >
      <div
        id={listId}
        role="listbox"
        aria-label={text.mentionListLabel}
        data-scope="combobox"
        data-part="content"
        data-variant="mention"
        data-state="open"
        data-status={staticSpecimen ? "open" : floating.status}
        data-side={staticSpecimen ? "top" : floating.side}
        data-align={staticSpecimen ? "start" : floating.align}
      >
        <div data-scope="combobox" data-part="viewport">
          {items.map((item, index) => {
            const match = matchRange(item.name, query);
            const characters = [...item.name];
            return (
              <div
                key={item.accountId}
                id={`${listId}-option-${index}`}
                role="option"
                aria-selected={index === activeIndex}
                data-scope="combobox"
                data-part="item"
                data-variant="mention"
                data-value={item.accountId}
                data-highlighted={index === activeIndex ? "" : undefined}
                data-online={item.online === true ? "" : undefined}
                onPointerMove={() => {
                  if (index !== activeIndex) onHover(index);
                }}
                // Pressing a row must not take focus from the input.
                onPointerDown={(event) => event.preventDefault()}
                onClick={() => onPick(item)}
              >
                <span data-scope="combobox" data-part="item-avatar" aria-hidden="true">
                  <HubAvatar seed={item.accountId} name={item.name} size="sm" standalone={false} />
                </span>
                <span data-scope="combobox" data-part="item-text" dir="auto" data-truncate="">
                  {match === null ? (
                    item.name
                  ) : (
                    <>
                      {characters.slice(0, match[0]).join("")}
                      <mark data-scope="combobox" data-part="item-match">
                        {characters.slice(match[0], match[1]).join("")}
                      </mark>
                      {characters.slice(match[1]).join("")}
                    </>
                  )}
                </span>
                {item.online === true && (
                  <span data-scope="combobox" data-part="item-status" data-type="meta">
                    {text.mentionOnline}
                  </span>
                )}
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );

  if (staticSpecimen) return open ? list : null;
  return floating.mounted ? <FloatingPortal root={root}>{list}</FloatingPortal> : null;
}
