// #173: what a locked chat's own route or pane shows while the Locked view is closed. The host
// already redacts every read, so the webview only draws this surface: the look's lock mark, the
// chat's name, the one line and one button that raises the gate. A passing gate opens the session
// and the chat loads; nothing else of the chat is drawn here.

import { LockKeyhole } from "lucide-react";
import { useRef, useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import { openChatLock } from "../../bridge/chatLockBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { HubStatusDialog } from "../../shared/ui/overlay/HubStatusDialog";
import { toast } from "../../shared/ui/overlay/toast";
import type { ChatKey } from "../groups/chatModel";
import { isChatLockSubmit } from "./chatLockKeyboard";
import { chatLockStore } from "./chatLockStore";
import "./chatLock.css";

export function LockedChatGate({ chat, name }: { chat: ChatKey; name: string }) {
  const { messages, locale } = useI18n();
  const copy = messages.chatLock;
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [passwordOpen, setPasswordOpen] = useState(false);
  const [password, setPassword] = useState("");

  async function open(usePassword: boolean) {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    try {
      const session = await openChatLock(
        { reason: copy.nativeReason, usePassword },
        usePassword ? password : null,
      );
      chatLockStore.getState().applySession(session);
      setPasswordOpen(false);
      setPassword("");
    } catch (error) {
      const code = commandErrorCode(error);
      if (!usePassword && code === "chat_lock_cancelled") {
        setPasswordOpen(true);
      } else if (code === "chat_lock_unavailable") {
        toast.show({ tone: "info", title: copy.noMethodTitle, description: copy.noMethodText });
      } else {
        toast.show({ tone: "danger", title: copy.gateTitle, description: commandErrorMessage(locale, code) });
      }
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  }

  return (
    <section className="locked-chat-gate" data-locked-chat-gate="" aria-label={name}>
      <LockKeyhole className="locked-chat-gate-mark" aria-hidden="true" size={40} />
      <h2 className="locked-chat-gate-name" dir="auto">{name}</h2>
      <p className="locked-chat-gate-line">{copy.refused}</p>
      <HubButton variant="primary" state={Boolean(busy) ? "busy" : "idle"} onClick={() => void open(false)}>{copy.passwordAction}</HubButton>
      <HubStatusDialog open={passwordOpen} onClose={() => { setPasswordOpen(false); setPassword(""); }}
        title={copy.gateTitle} closeLabel={copy.close} busy={busy}
        step={<>
          <p>{copy.passwordLine}</p>
          <HubField label={copy.passwordLabel} messageLines={2}>
            <HubSecretField value={password} revealLabel={copy.passwordShow} autoComplete="current-password" autoFocus
              onChange={(event) => setPassword(event.target.value)}
              onKeyDown={(event) => {
                if (!isChatLockSubmit(event.nativeEvent, busyRef.current)) return;
                event.preventDefault();
                void open(true);
              }} />
          </HubField>
        </>}
        footer={<HubButton variant="primary" disabled={busy} state={Boolean(busy) ? "busy" : "idle"} onClick={() => void open(true)}>{copy.passwordAction}</HubButton>} />
    </section>
  );
}
