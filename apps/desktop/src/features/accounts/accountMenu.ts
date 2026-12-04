// The account rows the switcher, the lock screen, the startup error screen and
// the phone's sheet share (#156): avatar or initials, the local label (else the
// display name as typed), a state dot and the check on the open one. A screen
// that must not show state only asks for the minimal row.

import type { ReactNode } from "react";

import type { HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import type { AccountSlotEntry } from "../../bridge/accountsBridge";
import type { MessageCatalog } from "../../i18n/types";
import { accountLabel } from "./accountActions";

type AccountText = MessageCatalog["accounts"];

export interface AccountMenuRowsOptions {
  entries: readonly AccountSlotEntry[];
  text: AccountText;
  /** The row's state line and dot; the lock and startup screens keep them out. */
  showState?: boolean;
  /** Leave the open account out (`Use another account`). */
  onlyInactive?: boolean;
  /** The row's avatar; the caller keeps the presentation in its own surface. */
  icon(entry: AccountSlotEntry, label: string, showState: boolean): ReactNode;
  onSelect(entry: AccountSlotEntry): void;
}

/** The account rows as one menu group; none with nothing to list. */
export function accountMenuItems({
  entries,
  text,
  showState = true,
  onlyInactive = false,
  icon,
  onSelect,
}: AccountMenuRowsOptions): HubMenuEntry[] {
  // A slot that never held an account is onboarding still to come, never an unnamed row to pick
  // (the picker leaves it out the same way).
  const rows = entries.filter((entry) => entry.state !== "setup" && (!onlyInactive || !entry.active));
  if (rows.length === 0) return [];
  return [{
    kind: "group",
    id: "switcher-accounts",
    items: rows.map((entry): HubMenuEntry => {
      const label = accountLabel(entry, text);
      return {
        kind: "checkbox",
        id: `account-${entry.slot}`,
        label,
        description: showState
          ? entry.state === "attention" ? text.row.attention
            : entry.unreadCount > 0 ? text.picker.unread(entry.unreadCount)
            : entry.pushWaiting ? text.row.pushWaiting : undefined
          : undefined,
        icon: icon(entry, label, showState),
        checked: entry.active,
        onCheckedChange: (checked) => {
          if (checked) onSelect(entry);
        },
      };
    }),
  }];
}
