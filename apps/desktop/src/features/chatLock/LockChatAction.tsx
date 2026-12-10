// #173: "Lock chat" in a chat's profile drawer. The row menu uses the same host commands; this
// surface keeps the one-time explanation, the gate (platform prompt or app password) and the
// no-method dialog, and leaves the row leaving the list to the list's own fade.

import { Lock, LockKeyhole } from "lucide-react";
import { useRef, useState } from "react";
import { useNavigate } from "react-router";

import { commandErrorCode } from "../../bridge/commandErrors";
import { setChatLock } from "../../bridge/chatLockBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { productLocationState, buildSettingsRoute } from "../../app/router/routeDescriptors";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { ProfileActionRow } from "../profile/ProfileActionRow";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { HubStatusDialog } from "../../shared/ui/overlay/HubStatusDialog";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import type { ChatKey } from "../groups/chatModel";
import { isChatLockSubmit } from "./chatLockKeyboard";
import { chatLockStore, chatLockIsLocked, useChatLockState } from "./chatLockStore";
import { purgeChatLockTraces } from "./chatLockPurge";
import { accountStorage } from "../../shared/storage/scopedStorage";

export function LockChatAction({ accountId, chat }: { accountId: string; chat: ChatKey }) {
  const { messages, locale } = useI18n();
  const copy = messages.chatLock;
  const navigate = useNavigate();
  const confirm = useConfirm();
  const lock = useChatLockState();
  const locked = chatLockIsLocked(chat);
  const [passwordOpen, setPasswordOpen] = useState(false);
  const [password, setPassword] = useState("");
  const [gateError, setGateError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [noMethod, setNoMethod] = useState(false);

  async function run(usePassword: boolean) {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setGateError(null);
    try {
      const status = await setChatLock(
        chat,
        !locked,
        { reason: copy.nativeReason, usePassword },
        usePassword ? password : null,
      );
      chatLockStore.getState().applyStatus(status);
      if (!locked) purgeChatLockTraces(accountId, new Set([chat]));
      const session = chatLockStore.getState().session;
      if (session !== null) {
        chatLockStore.getState().applySession({ ...session, status, chats: status.locked });
      }
      setPasswordOpen(false);
      setPassword("");
      toast.show({ tone: "positive", title: locked ? copy.toastUnlocked : copy.toastLocked });
    } catch (error) {
      const code = commandErrorCode(error);
      if (!usePassword && code === "chat_lock_cancelled") {
        setPasswordOpen(true);
      } else if (code === "chat_lock_unavailable") {
        setPasswordOpen(false);
        setNoMethod(true);
      } else {
        setGateError(commandErrorMessage(locale, code));
      }
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  }

  async function ask() {
    if (locked) {
      const answer = await confirm({ title: copy.unlockTitle, description: copy.unlockText, confirmLabel: copy.unlockAction });
      if (answer.status !== "confirmed") return;
      await run(true);
      return;
    }
    if (lock.status?.canLock === false) {
      setNoMethod(true);
      return;
    }
    const explained = (() => {
      try {
        return accountStorage.getItem(`hub.chat-lock.explained.v1:${accountId}`) === "1";
      } catch {
        return false;
      }
    })();
    if (!explained) {
      const answer = await confirm({ title: copy.firstLockTitle, description: copy.firstLockText, confirmLabel: copy.firstLockAction });
      if (answer.status !== "confirmed") return;
      try {
        accountStorage.setItem(`hub.chat-lock.explained.v1:${accountId}`, "1");
      } catch {
        // The one-time note may show again.
      }
    }
    await run(false);
  }

  return (
    <>
      <ProfileActionRow
        icon={locked ? <LockKeyhole aria-hidden="true" /> : <Lock aria-hidden="true" />}
        busy={Boolean(busy)} disabled={Boolean(busy)} onClick={() => void ask()}>
        {locked ? copy.menuUnlock : copy.menuLock}
      </ProfileActionRow>
      <HubStatusDialog open={passwordOpen} onClose={() => { setPasswordOpen(false); setPassword(""); setGateError(null); }}
        title={copy.gateTitle} closeLabel={copy.close} busy={busy}
        step={<>
          <p>{copy.passwordLine}</p>
          <HubField label={copy.passwordLabel} error={gateError} messageLines={2}>
            <HubSecretField value={password} revealLabel={copy.passwordShow} autoComplete="current-password" autoFocus
              onChange={(event) => setPassword(event.target.value)}
              onKeyDown={(event) => {
                if (!isChatLockSubmit(event.nativeEvent, busyRef.current)) return;
                event.preventDefault();
                void run(true);
              }} />
          </HubField>
        </>}
        footer={<HubButton variant="primary" disabled={busy} state={Boolean(busy) ? "busy" : "idle"} onClick={() => void run(true)}>{copy.passwordAction}</HubButton>} />
      <HubStatusDialog open={noMethod} onClose={() => setNoMethod(false)} title={copy.noMethodTitle}
        closeLabel={copy.close} step={<p>{copy.noMethodText}</p>}
        footer={<HubButton variant="primary" onClick={() => { setNoMethod(false); void navigate(buildSettingsRoute("privacy"), { state: productLocationState(accountId) }); }}>{copy.noMethodAction}</HubButton>} />
    </>
  );
}
