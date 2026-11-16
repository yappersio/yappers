// #182: the drawer's one row. Its right side reads the outgoing row's state; the (?) holds the
// benefit-first explanation, so the row itself stays one short line.

import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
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
    <div
      data-scope="history-share"
      data-part="drawer-row"
      className="hub-has-scope hub-scope-history-share hub-has-part hub-part-drawer-row"
    >
      <HubButton
        type="button"
        variant="quiet"
        size="sm"
        onClick={() => show(accountId, peerAccountId, name)}
      >
        {text.drawerRow}
      </HubButton>
      <HubInfoTip label={text.tipLabel}>{text.tip(name)}</HubInfoTip>
      {stateText !== null && (
        <span
          data-type="caption"
          data-scope="history-share"
          data-part="drawer-state"
          className="hub-has-scope hub-scope-history-share hub-has-part hub-part-drawer-state"
        >
          {stateText}
        </span>
      )}
    </div>
  );
}
