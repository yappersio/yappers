import { Pencil, Settings, Trash2 } from "lucide-react";

import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";

/** A DOM node as far as the check below reads it. */
interface MenuTarget {
  getAttribute(name: string): string | null;
}

/**
 * Whether a right click landed on the channel list's own empty space (test
 * round 1, T29b; pure): the list's box, or a category's around its header
 * and rows. A row, a header, a button or a voice member has a say of its own.
 * The check reads the target, not `defaultPrevented`: the app suppresses the
 * native menu for every right click before any handler runs.
 */
export function isChannelListEmptySpace(
  target: MenuTarget | null,
  list: MenuTarget | null,
): boolean {
  if (target === null) return false;
  if (target === list) return true;
  return (
    target.getAttribute("data-scope") === "channel-list" &&
    target.getAttribute("data-part") === "category"
  );
}

/** What a channel row's menu offers an account that manages channels. */
export interface ScopedChannelMenuInput {
  labels: { edit: string; settings: string; remove: string };
  edit(): void;
  openSettings(): void;
  remove(): void;
  /** The moves (`ScopedChannelMoves.menuEntries`), between the settings and the deletion. */
  moves: readonly HubMenuEntry[];
}

/**
 * A channel row's actions menu for an account that holds `manage_channels`
 * (test round 1, T29b; pure): Edit (name, topic, icon), the channel's
 * settings, its moves, then Delete in danger tone behind a separator, so the
 * one action that cannot be undone never sits beside the ones that can. A
 * reader who may not manage channels has no menu at all, so the caller asks
 * this only for one who does; both the text and the voice rows use it, so
 * their menus agree.
 */
export function scopedChannelMenuEntries(input: ScopedChannelMenuInput): HubMenuEntry[] {
  return [
    {
      id: "edit",
      label: input.labels.edit,
      icon: <Pencil aria-hidden="true" />,
      onSelect: input.edit,
    },
    {
      id: "settings",
      label: input.labels.settings,
      icon: <Settings aria-hidden="true" />,
      onSelect: input.openSettings,
    },
    ...input.moves,
    { kind: "separator", id: "before-delete" },
    {
      id: "delete",
      label: input.labels.remove,
      icon: <Trash2 aria-hidden="true" />,
      tone: "danger",
      onSelect: input.remove,
    },
  ];
}
