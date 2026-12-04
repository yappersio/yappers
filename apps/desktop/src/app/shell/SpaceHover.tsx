// The hover of one switcher Space, in every look: a Space that is here shows its
// peek card; a join request that is not answered yet shows a plain tooltip
// saying what it waits for ("Waiting for someone to let you in"). The tooltip
// opens on keyboard focus too, and the anchor is rendered the same either way
// (the tooltip wraps the same button), so nothing around it moves.

import type { ComponentProps } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { HubHoverCard } from "../../shared/ui/overlay/HubHoverCard";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import type { PendingJoinState, SwitcherSpaceItem } from "./switcherModel";

type PendingText = Pick<MessageCatalog["scopedSpaces"],
  "pendingJoinHoverWaiting" | "pendingJoinHoverWaitingForMember" | "pendingJoinHoverDeclined">;

/** What a pending Space's hover says for its state (pure). */
export function pendingJoinHoverText(text: PendingText, state: PendingJoinState | null | undefined): string | null {
  switch (state) {
    case "waiting": return text.pendingJoinHoverWaiting;
    case "waitingForMember": return text.pendingJoinHoverWaitingForMember;
    case "declined": return text.pendingJoinHoverDeclined;
    default: return null;
  }
}

export function SpaceHover({ item, placement, ...card }: ComponentProps<typeof HubHoverCard> & { item: SwitcherSpaceItem }) {
  const { messages } = useI18n();
  const pending = item.pendingJoin ? pendingJoinHoverText(messages.scopedSpaces, item.pendingJoinState) : null;
  if (pending === null) return <HubHoverCard placement={placement} {...card} />;
  return <HubTooltip content={pending} placement={placement}>{card.children}</HubTooltip>;
}
