// #173: Settings > Privacy's "Reset secret code" row. It is always present (so its absence never
// reveals a hidden entry), passes the gate, and clears the code and the hidden mode while the
// chats stay locked.

import { LockKeyhole } from "lucide-react";
import { useRef, useState } from "react";

import { resetChatLockCode } from "../../bridge/chatLockBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { HubStatusDialog } from "../../shared/ui/overlay/HubStatusDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { isChatLockSubmit } from "./chatLockKeyboard";
import { chatLockStore } from "./chatLockStore";

export function ChatLockResetGroup() {
  const { locale, messages } = useI18n();
  const copy = messages.chatLock;
  const [passwordOpen, setPasswordOpen] = useState(false);
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [error, setError] = useState<string | null>(null);

  async function reset(usePassword: boolean) {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    try {
      const status = await resetChatLockCode(
        { reason: copy.nativeReason, usePassword },
        password === "" ? null : password,
      );
      chatLockStore.getState().applyStatus(status);
      setPassword("");
      setPasswordOpen(false);
      toast.show({ tone: "positive", title: copy.toastReset });
    } catch (failure) {
      const code = commandErrorCode(failure);
      if (code === "chat_lock_cancelled" && !usePassword) {
        setPasswordOpen(true);
      } else {
        setError(commandErrorMessage(locale, code));
      }
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  }

  return (
    <>
      <HubButton
        variant="ghost"
        data-settings-action="reset-chat-lock-code"
        icon={<LockKeyhole size={18} />}
        onClick={() => void reset(false)}
      >
        {copy.resetRow}
      </HubButton>
      <HubStatusDialog
        open={passwordOpen}
        onClose={() => { setPasswordOpen(false); setPassword(""); setError(null); }}
        title={copy.resetTitle}
        closeLabel={copy.close}
        busy={busy}
        step={
          <>
            <p>{copy.passwordLine}</p>
            <HubField label={copy.passwordLabel} error={error} messageLines={2}>
              <HubSecretField
                value={password}
                revealLabel={copy.passwordShow}
                autoComplete="current-password"
                autoFocus
                onChange={(event) => setPassword(event.target.value)}
                onKeyDown={(event) => {
                  if (!isChatLockSubmit(event.nativeEvent, busyRef.current)) return;
                  event.preventDefault();
                  void reset(true);
                }}
              />
            </HubField>
          </>
        }
        footer={
          <HubButton variant="primary" disabled={busy} state={Boolean(busy) ? "busy" : "idle"} onClick={() => void reset(true)}>
            {copy.resetAction}
          </HubButton>
        }
      />
    </>
  );
}
