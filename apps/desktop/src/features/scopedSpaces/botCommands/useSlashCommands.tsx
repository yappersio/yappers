// The composer's slash menu (docs/design/bot-accounts.md, "Commands"): a "/" that opens the draft
// lists the commands of the channel's bots; Arrow Up and Down move, Enter and Tab pick, Escape
// closes it and keeps the text. Keys an IME is composing with are left alone. On a phone the
// commands open as a sheet instead, grouped by bot.

import { useEffect, useId, useMemo, useState, type KeyboardEvent, type ReactNode } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { MobileMenuSheet } from "../../../mobile/MobileMenu";
import { isMobileRuntime } from "../../../shared/platform/mobileRuntime";
import { isImeKey } from "../../../shared/ui/composite/sendMorphModel";
import type { HubMenuEntry } from "../../../shared/ui/primitive/menuModel";

import { slashItems, slashQuery, type SlashBot, type SlashItem } from "./botCommandModel";
import { SlashCommandList } from "./SlashCommandList";

export interface SlashCommands {
  /** The list (or the phone's sheet), to put in the composer's tree. */
  list: ReactNode;
  /** Takes the keys the open list needs; `true` when it took this one. */
  onKeyDown(event: KeyboardEvent<HTMLTextAreaElement>): boolean;
  inputAria: {
    "aria-autocomplete"?: "list";
    "aria-controls"?: string;
    "aria-activedescendant"?: string;
  };
  open: boolean;
}

export type SlashKey = Pick<KeyboardEvent<HTMLTextAreaElement>,
  "key" | "keyCode" | "shiftKey" | "ctrlKey" | "altKey" | "metaKey" | "nativeEvent" | "preventDefault">;

/**
 * What a key does to an open slash menu of `count` rows: a new active row, a pick, a close, or
 * nothing (`null`: the composer keeps the key). An IME's keys and modified keys are never taken.
 */
export function slashKeyAction(
  event: SlashKey,
  count: number,
  activeIndex: number,
): { kind: "move"; index: number } | { kind: "pick"; index: number } | { kind: "close" } | null {
  if (count === 0 || isImeKey({ isComposing: event.nativeEvent.isComposing, keyCode: event.keyCode })) return null;
  if (event.ctrlKey || event.altKey || event.metaKey) return null;
  switch (event.key) {
    case "ArrowDown":
      return { kind: "move", index: (activeIndex + 1) % count };
    case "ArrowUp":
      return { kind: "move", index: (activeIndex - 1 + count) % count };
    case "Enter":
      return event.shiftKey ? null : { kind: "pick", index: activeIndex };
    case "Tab":
      return event.shiftKey ? null : { kind: "pick", index: activeIndex };
    case "Escape":
      return { kind: "close" };
    default:
      return null;
  }
}

export function useSlashCommands({ enabled, value, anchor, bots, onPick }: {
  enabled: boolean;
  value: string;
  anchor: HTMLElement | null;
  bots: readonly SlashBot[];
  onPick(item: SlashItem): void;
}): SlashCommands {
  const { messages } = useI18n();
  const listId = useId();
  const query = enabled ? slashQuery(value) : null;
  const items = useMemo(() => (query === null ? [] : slashItems(bots, query)), [bots, query]);
  const [activeIndex, setActiveIndex] = useState(0);
  // The draft Escape closed the list on: it stays closed until the draft changes.
  const [dismissed, setDismissed] = useState<string | null>(null);
  const open = query !== null && items.length > 0 && dismissed !== value;
  useEffect(() => setActiveIndex(0), [query]);
  const active = Math.min(activeIndex, Math.max(0, items.length - 1));

  const pick = (item: SlashItem) => {
    setDismissed(value);
    onPick(item);
  };

  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>): boolean => {
    if (!open) return false;
    const action = slashKeyAction(event, items.length, active);
    if (action === null) return false;
    event.preventDefault();
    if (action.kind === "move") setActiveIndex(action.index);
    else if (action.kind === "pick") pick(items[action.index]!);
    else setDismissed(value);
    return true;
  };

  const phone = isMobileRuntime();
  const sheet: HubMenuEntry[] = phone && open
    ? bots
      .map((bot) => ({
        kind: "group" as const,
        id: bot.accountId,
        label: bot.name,
        items: items
          .filter((item) => item.bot === bot)
          .map((item) => ({
            id: `${bot.accountId}:${item.command.name}`,
            label: `/${item.command.name}`,
            description: item.command.description,
            onSelect: () => pick(item),
          })),
      }))
      .filter((group) => group.items.length > 0)
    : [];

  const list = phone
    ? open && <MobileMenuSheet label={messages.botCommands.listLabel} items={sheet} opener={anchor}
      onClose={() => setDismissed(value)} />
    : <SlashCommandList anchor={anchor} open={open} items={items} activeIndex={active} listId={listId}
      onHover={setActiveIndex} onPick={pick} onDismiss={() => setDismissed(value)} />;

  return {
    list,
    onKeyDown,
    inputAria: open && !phone
      ? { "aria-autocomplete": "list", "aria-controls": listId, "aria-activedescendant": `${listId}-option-${active}` }
      : {},
    open,
  };
}
