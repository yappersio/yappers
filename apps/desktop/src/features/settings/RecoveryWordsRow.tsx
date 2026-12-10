import { ShieldAlert } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { recoveryWordsAvailable, revealRecoveryWords, commandErrorCode } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useAppLockStore, appLockStore, appLockPhaseOf } from "../lock/appLockStore";
import { RecoveryWordsGrid } from "../recovery/RecoveryWordsGrid";
import { RecoveryWordsStatus, useRecoveryWordsActions } from "../recovery/RecoveryWordsActions";
import { SettingsRow } from "./SettingsPage";
import { revealRecoveryWordsSteps } from "./recoveryRevealError";
import { toast } from "../../shared/ui/overlay/toast";

export function RecoveryWordsRow({ accountId }: { accountId: string }) {
  const { messages, locale } = useI18n();
  const text = messages.recovery;
  const confirm = useConfirm();
  const [available, setAvailable] = useState(false);
  const [words, setWords] = useState<string[] | null>(null);
  const [busy, setBusy] = useState(false);
  const passwordSet = useAppLockStore((state) => state.status?.passwordSet === true);
  const open = useAppLockStore((state) => appLockPhaseOf(state) === "open");
  const active = useRef(false);
  useEffect(() => {
    active.current = true;
    void recoveryWordsAvailable().then((value) => { if (active.current) setAvailable(value); }, () => {});
    return () => { active.current = false; };
  }, [accountId]);
  useEffect(() => { if (!open) setWords(null); }, [open]);

  async function reveal() {
    if (busy) return;
    const lockSeq = appLockStore.getState().status?.seq;
    const isCurrent = () => active.current && appLockPhaseOf(appLockStore.getState()) === "open"
      && appLockStore.getState().status?.seq === lockSeq;
    setBusy(true);
    try {
      await revealRecoveryWordsSteps({
        passwordSet,
        askPassword: (action) => confirm({
          title: text.showWords,
          description: text.showWordsWarning,
          confirmLabel: text.showWords,
          initialFocus: "cancel",
          password: { label: messages.lock.passwordLabel, revealLabel: messages.settings.accountBackupRevealPassword },
          target: { key: accountId, isCurrent },
          action,
        }),
        reveal: (password) => revealRecoveryWords(password, locale),
        show: (revealed) => { if (isCurrent()) setWords(revealed); },
        fail: (message) => { if (isCurrent()) toast.show({ tone: "danger", title: message }); },
        errorCode: commandErrorCode,
        text,
      });
    } finally {
      if (active.current) setBusy(false);
    }
  }

  if (!available) return null;
  return <>
    <SettingsRow label={text.showWords}>
      <HubButton type="button" variant="danger" icon={<ShieldAlert aria-hidden="true" />} state={Boolean(busy) ? "busy" : "idle"} onClick={() => void reveal()}>{text.showWords}</HubButton>
    </SettingsRow>
    {words !== null && <RecoveryWordsModal words={words} onClose={() => setWords(null)} />}
  </>;
}

/** Mounted only while visible: closing releases the phrase and all action closures. */
function RecoveryWordsModal({ words, onClose }: { words: string[]; onClose(): void }) {
  const { messages } = useI18n();
  const text = messages.recovery;
  const actions = useRecoveryWordsActions(words.join(" "));
  return <HubDialog open onClose={onClose} title={text.showWords} description={text.showWordsWarning}
    closeLabel={messages.common.close} size="md"
    footer={<>
      <HubButton type="button" state={actions.copyState} doneLabel={text.wordsCopied} onClick={actions.copy}>{text.wordsCopy}</HubButton>
      <HubButton type="button" variant="primary" onClick={onClose}>{text.showWordsDone}</HubButton>
    </>}>
    <RecoveryWordsGrid words={words} />
    <RecoveryWordsStatus actions={actions} />
  </HubDialog>;
}
