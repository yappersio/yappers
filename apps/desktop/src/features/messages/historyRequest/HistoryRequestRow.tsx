// #182: the drawer's one row. Its right side reads the outgoing row's state; the (?) holds the
// benefit-first explanation, so the row itself stays one short line.

import { useI18n } from "../../../i18n/I18nProvider";
import { History } from "lucide-react";

import { ProfileActionRow } from "../../profile/ProfileActionRow";
import { HubInfoTip } from "../../../shared/ui/primitive/HubInfoTip";
import { useChatLockHides } from "../../chatLock/chatLockStore";
import { useHistoryShare } from "./store";
import { useHistoryRequestUi } from "./ui";

export function HistoryRequestRow({
  accountId,
  peerAccountId,
  name,
}: {
  accountId: string;
  peerAccountId: string;
  name: string;
}) {
  const { messages } = useI18n();
  const text = messages.messages.historyShare;
  // #173: a locked chat shows nothing of its own while the Locked chats session is closed.
  const locked = useChatLockHides(`dm:${peerAccountId}`);
  const state = useHistoryShare(accountId, peerAccountId);
  const show = useHistoryRequestUi((store) => store.show);
  if (locked) return null;
  const outgoing = state?.outgoing ?? null;
  const stateText =
    outgoing?.state === "asked"
      ? text.stateAsked
      : outgoing?.state === "getting"
        ? text.stateGetting
        : outgoing?.state === "done"
          ? text.stateAdded
          : null;
  return (
    <ProfileActionRow
      icon={<History aria-hidden="true" />}
      chevron
      state={stateText}
      tip={<HubInfoTip label={text.tipLabel}>{text.tip(name)}</HubInfoTip>}
      onClick={() => show(accountId, peerAccountId, name)}
    >
      {text.drawerRow}
    </ProfileActionRow>
  );
}
