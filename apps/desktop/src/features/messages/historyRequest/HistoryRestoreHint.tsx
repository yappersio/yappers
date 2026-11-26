// #182: one plain line at the top of a restored device's conversation. It goes when the person
// asks or dismisses it, and never for a conversation with a live ask already.

import { History } from "lucide-react";
import { useState } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { accountStorage } from "../../../shared/storage/scopedStorage";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { useChatLockHides } from "../../chatLock/chatLockStore";
import { useHistoryShare } from "./store";
import { useHistoryRequestUi } from "./ui";

const DISMISSED_PREFIX = "hub.history-restore-hint.v1:";

function readDismissed(key: string): boolean {
  try {
    return accountStorage.getItem(key) === "1";
  } catch {
    return false;
  }
}

function rememberDismissed(key: string): void {
  try {
    accountStorage.setItem(key, "1");
  } catch {
    // A browser without storage still dismisses for this render.
  }
}

export function HistoryRestoreHint({
  accountId,
  peerAccountId,
  name,
  restoredAtMs,
}: {
  accountId: string;
  peerAccountId: string;
  name: string;
  restoredAtMs: number | null;
}) {
  const { messages } = useI18n();
  const text = messages.messages.historyShare;
  // A later restore has a new mark and offers the hint again.
  const key = `${DISMISSED_PREFIX}${accountId}:${peerAccountId}:${restoredAtMs ?? 0}`;
  const [dismissed, setDismissed] = useState(() => readDismissed(key));
  // #173: a locked chat's hint waits for its open Locked chats session.
  const locked = useChatLockHides(`dm:${peerAccountId}`);
  const state = useHistoryShare(accountId, peerAccountId);
  const show = useHistoryRequestUi((store) => store.show);
  if (locked || restoredAtMs === null || dismissed) return null;
  if (state?.outgoing !== null && state?.outgoing !== undefined) return null;
  // A friend's own pending ask already has the card's full attention.
  if (
    state?.incoming !== null &&
    state?.incoming !== undefined &&
    state.incoming.state !== "sent" &&
    state.incoming.state !== "stopped"
  ) {
    return null;
  }
  return (
    <div
      data-scope="history-share"
      data-part="restore-hint"
      className="hub-has-scope hub-scope-history-share hub-has-part hub-part-restore-hint"
    >
      <History
        aria-hidden="true"
        focusable={false}
        data-scope="history-share"
        data-part="restore-icon"
        className="hub-has-scope hub-scope-history-share hub-has-part hub-part-restore-icon"
      />
      <p
        data-type="caption"
        data-scope="history-share"
        data-part="restore-line"
        className="hub-has-scope hub-scope-history-share hub-has-part hub-part-restore-line"
      >
        {text.restoreHint}
      </p>
      <HubButton
        type="button"
        variant="ghost"
        size="sm"
        onClick={() => {
          rememberDismissed(key);
          setDismissed(true);
          show(accountId, peerAccountId, name);
        }}
      >
        {text.restoreAction}
      </HubButton>
      <HubButton
        type="button"
        variant="ghost"
        size="sm"
        aria-label={text.dismiss}
        onClick={() => {
          rememberDismissed(key);
          setDismissed(true);
        }}
      >
        {messages.common.close}
      </HubButton>
    </div>
  );
}
