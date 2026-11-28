// The composer's slash menu (docs/design/bot-accounts.md, "Commands"): the commands of the
// channel's bots that the letters after "/" name, grouped by bot with its avatar and BOT badge. It
// draws in the mention list's combobox anatomy, so every look styles it as it styles that list.
// DOM focus stays in the composer, which names the active row through `aria-activedescendant`.

import { FloatingPortal } from "@floating-ui/react";
import { useLayoutEffect } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { anatomyProps } from "../../../shared/ui/anatomy";
import { useLayer } from "../../../shared/ui/overlay/layerStack";
import { useHubFloating } from "../../../shared/ui/overlay/useHubFloating";
import { useLayerRoot } from "../../../shared/ui/overlay/useLayerRoot";
import { HubAvatar } from "../../../shared/ui/primitive/HubAvatar";
import { BotBadge } from "../../people/BotBadge";

import type { SlashItem } from "./botCommandModel";

export interface SlashCommandListProps {
  anchor: HTMLElement | null;
  open: boolean;
  items: readonly SlashItem[];
  activeIndex: number;
  listId: string;
  onHover(index: number): void;
  onPick(item: SlashItem): void;
  onDismiss(): void;
  /** `false`: a static specimen (markup tests), rendered in place. */
  portal?: boolean;
}

const part = (name: string) => `hub-has-scope hub-scope-combobox hub-has-part hub-part-${name}`;

export function SlashCommandList({
  anchor,
  open,
  items,
  activeIndex,
  listId,
  onHover,
  onPick,
  onDismiss,
  portal = true,
}: SlashCommandListProps) {
  const { messages } = useI18n();
  const text = messages.botCommands;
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

  useLayoutEffect(() => {
    if (!open || staticSpecimen) return;
    floating.refs.floating.current?.querySelector<HTMLElement>('[role="option"][data-highlighted]')
      ?.scrollIntoView({ block: "nearest" });
  }, [activeIndex, floating.refs.floating, open, staticSpecimen]);

  useLayer(open && !staticSpecimen, {
    kind: "combobox",
    element: () => floating.refs.floating.current,
    inside: (target) => anchor?.contains(target) ?? false,
    onDismiss: () => onDismiss(),
  });

  if (items.length === 0) return null;
  const list = (
    <div
      {...anatomyProps("div", {
        ...(staticSpecimen
          ? { "data-side": "top" as const, "data-align": "start" as const, "data-positioned": "" }
          : floating.positionerProps),
        "data-scope": "combobox",
        "data-part": "positioner",
        "data-variant": "mention",
        "data-static": staticSpecimen ? "" : undefined,
      })}
    >
      <div
        id={listId}
        role="listbox"
        aria-label={text.listLabel}
        data-scope="combobox"
        data-part="content"
        data-variant="mention"
        data-suggestion-kind="command"
        data-state="open"
        data-status={staticSpecimen ? "open" : floating.status}
        data-side={staticSpecimen ? "top" : floating.side}
        data-align={staticSpecimen ? "start" : floating.align}
        className={part("content")}
      >
        <div data-scope="combobox" data-part="viewport" className={part("viewport")}>
          {items.map((item, index) => {
            const firstOfBot = index === 0 || items[index - 1]!.bot !== item.bot;
            return (
              <div
                key={`${item.bot.accountId}:${item.command.name}`}
                id={`${listId}-option-${index}`}
                role="option"
                aria-selected={index === activeIndex}
                aria-label={text.optionLabel(item.command.name, item.bot.name)}
                data-scope="combobox"
                data-part="item"
                data-variant="mention"
                data-value={item.command.name}
                data-first-of-bot={firstOfBot ? "" : undefined}
                data-highlighted={index === activeIndex ? "" : undefined}
                onPointerMove={() => {
                  if (index !== activeIndex) onHover(index);
                }}
                // Pressing a row must not take focus from the input.
                onPointerDown={(event) => event.preventDefault()}
                onClick={() => onPick(item)}
                className={part("item")}
              >
                <span data-scope="combobox" data-part="item-avatar" aria-hidden="true" className={part("item-avatar")}>
                  <HubAvatar seed={item.bot.accountId} name={item.bot.name} size="sm" standalone={false} />
                </span>
                <span data-scope="combobox" data-part="item-text" dir="auto" data-truncate="" className={part("item-text")}>
                  /{item.command.name}
                  <span data-scope="combobox" data-part="item-emoji-name" data-type="caption" className={part("item-emoji-name")}>
                    {item.command.description}
                  </span>
                </span>
                {firstOfBot && (
                  <span data-scope="combobox" data-part="item-status" data-type="meta" className={part("item-status")}>
                    <span data-user-text="">{item.bot.name}</span> <BotBadge />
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
