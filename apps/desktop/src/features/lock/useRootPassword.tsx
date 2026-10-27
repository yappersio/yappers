import { useEffect, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { useAppLockStore } from "./appLockStore";

/** A short-lived secret for one signature. Closing or changing accounts cancels it. */
export function useRootPassword(accountId: string) {
  const { messages } = useI18n();
  const text = messages.settings;
  const passwordSet = useAppLockStore((state) => state.status?.passwordSet === true);
  const pending = useRef<((secret: string | null) => void) | null>(null);
  const [open, setOpen] = useState(false);
  const [typed, setTyped] = useState("");
  const answer = (secret: string | null) => {
    const resolve = pending.current;
    pending.current = null;
    setOpen(false);
    setTyped("");
    resolve?.(secret);
  };
  useEffect(() => {
    setOpen(false);
    setTyped("");
    return () => {
      pending.current?.(null);
      pending.current = null;
    };
  }, [accountId]);
  function request(): Promise<string | null> {
    if (!passwordSet) return Promise.resolve("");
    pending.current?.(null);
    return new Promise((resolve) => {
      pending.current = resolve;
      setTyped("");
      setOpen(true);
    });
  }
  const prompt = (
    <HubDialog
      open={open}
      onClose={() => answer(null)}
      size="sm"
      mobilePresentation="compact"
      title={text.accountBackupPasswordTitle}
      description={text.accountBackupPasswordReason}
      closeLabel={messages.common.close}
      footer={
        <>
          <HubButton variant="secondary" onClick={() => answer(null)}>
            {messages.common.cancel}
          </HubButton>
          <HubButton variant="primary" disabled={!typed} onClick={() => answer(typed)}>
            {text.accountBackupPasswordContinue}
          </HubButton>
        </>
      }
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (typed) answer(typed);
        }}
      >
        <HubField label={text.accountBackupPassword} labelHidden>
          <HubSecretField
            value={typed}
            onChange={(event) => setTyped(event.target.value)}
            autoComplete="current-password"
            maxLength={1024}
            autoFocus
            revealLabel={text.accountBackupRevealPassword}
          />
        </HubField>
      </form>
    </HubDialog>
  );
  return { request, prompt };
}
