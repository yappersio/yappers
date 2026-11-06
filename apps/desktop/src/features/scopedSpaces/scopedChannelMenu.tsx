import { ChevronsDownUp, ChevronsUpDown, Pencil, Plus, RefreshCw, Settings, ShieldCheck, Trash2 } from "lucide-react";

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
  /**
   * "Sync with category" (0.0.1 test #39), for a channel in a category that has permission rules
   * of its own and a reader who manages roles; `null` otherwise.
   */
  sync: { label: string; run(): void } | null;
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
    ...(input.sync === null
      ? []
      : [
          {
            id: "sync-permissions",
            label: input.sync.label,
            icon: <RefreshCw aria-hidden="true" />,
            onSelect: input.sync.run,
          } satisfies HubMenuEntry,
        ]),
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

/** What a category header's menu offers an account that manages channels. */
export interface ScopedCategoryMenuInput {
  labels: {
    rename: string;
    createHere: string;
    collapse: string;
    expand: string;
    permissions: string;
    remove: string;
  };
  /** Whether the category is open now: the entry then collapses it, else expands it. */
  open: boolean;
  /** The reader holds `manage_roles`: the category's Permissions entry is offered. */
  canManageRoles: boolean;
  rename(): void;
  createHere(): void;
  toggle(): void;
  openPermissions(): void;
  remove(): void;
}

/**
 * A category header's actions menu for an account that holds `manage_channels` (0.0.1 test #38;
 * pure), in the channel menu's order and style: Rename, Create channel here, Collapse or Expand,
 * Permissions for one who manages roles, then Delete in danger tone behind a separator. A reader
 * who may not manage channels has no menu at all.
 */
export function scopedCategoryMenuEntries(input: ScopedCategoryMenuInput): HubMenuEntry[] {
  return [
    { id: "rename", label: input.labels.rename, icon: <Pencil aria-hidden="true" />, onSelect: input.rename },
    { id: "create-here", label: input.labels.createHere, icon: <Plus aria-hidden="true" />, onSelect: input.createHere },
    {
      id: "toggle",
      label: input.open ? input.labels.collapse : input.labels.expand,
      icon: input.open ? <ChevronsDownUp aria-hidden="true" /> : <ChevronsUpDown aria-hidden="true" />,
      onSelect: input.toggle,
    },
    ...(input.canManageRoles
      ? [
          {
            id: "permissions",
            label: input.labels.permissions,
            icon: <ShieldCheck aria-hidden="true" />,
            onSelect: input.openPermissions,
          } satisfies HubMenuEntry,
        ]
      : []),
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
