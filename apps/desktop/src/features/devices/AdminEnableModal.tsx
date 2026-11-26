import { Eye, EyeOff, KeyRound } from "lucide-react";
import { useId, useRef, useState, type ClipboardEvent, type FormEvent } from "react";

import { commandErrorCode, enableDeviceAdmin, type AppSnapshot } from "../../bridge/backend";
import { useRootPassword } from "../lock/useRootPassword";
import { useI18n } from "../../i18n/I18nProvider";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";

const DEFAULT_WORD_COUNT = 12;
const MAX_WORD_COUNT = 24;

export function AdminEnableModal({
  sessionId,
  accountId,
  onSnapshot,
  onClose,
  portal,
}: {
  sessionId: number;
  accountId: string;
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const password = useRootPassword(accountId);
  const [words, setWords] = useState<string[]>(() => Array(DEFAULT_WORD_COUNT).fill(""));
  const [revealed, setRevealed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const fields = useRef<(HTMLInputElement | null)[]>([]);
  const formId = useId();
  const hasWords = words.some((word) => word.trim() !== "");

  function close() {
    if (busy) return;
    setWords(Array(DEFAULT_WORD_COUNT).fill(""));
    onClose();
  }

  /** A pasted or typed value carrying more than one word distributes from `index`, growing the grid. */
  function setWordAt(index: number, value: string) {
    const typed = value.trim().split(/\s+/).filter(Boolean);
    setWords((current) => {
      const next = [...current];
      if (typed.length <= 1) {
        next[index] = value;
        return next;
      }
      while (next.length < Math.min(MAX_WORD_COUNT, index + typed.length)) next.push("");
      typed.forEach((word, offset) => {
        if (index + offset < next.length) next[index + offset] = word;
      });
      return next;
    });
  }

  function onPaste(index: number, event: ClipboardEvent<HTMLInputElement>) {
    const text = event.clipboardData.getData("text");
    if (!/\s/.test(text.trim())) return;
    event.preventDefault();
    setWordAt(index, text);
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    const seedWords = words.map((word) => word.trim()).filter(Boolean).join(" ");
    if (seedWords === "" || busy) return;
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    setBusy(true);
    setErrorCode(null);
    try {
      const secret = await password.request();
      if (secret === null) return;
      const snapshot = await enableDeviceAdmin(seedWords, secret === "" ? undefined : secret);
      if (snapshot.account.state !== "ready" || snapshot.account.accountId !== accountId) {
        setErrorCode("device_admin_response_target_mismatch");
        operation.invalidate();
        return;
      }
      setWords(Array(DEFAULT_WORD_COUNT).fill(""));
      onSnapshot(snapshot);
      operation.complete();
    } catch (error) {
      setErrorCode(commandErrorCode(error));
    } finally {
      operation.release();
      setBusy(false);
    }
  }

  return (
    <>
    <HubDialog
      open
      portal={portal}
      onClose={close}
      size="md"
      mobilePresentation="page"
      dismissLocked={busy}
      busy={busy}
      closeLabel={messages.common.close}
      title={messages.devices.enableAdmin}
      description={messages.devices.enableAdminSubtitle}
      feedback={
        errorCode === null ? null : (
          <p data-scope="dialog" data-part="feedback-notice" data-tone="danger" data-selectable=""
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
          >
            {messages.devices.error(errorCode)}
          </p>
        )
      }
      footer={
        <>
          <div data-scope="dialog" data-part="footer-secondary"
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer-secondary"
          >
            <HubButton type="button" variant="secondary" disabled={busy} onClick={close}>
              {messages.common.cancel}
            </HubButton>
          </div>
          <HubButton
            type="submit"
            form={formId}
            variant="primary"
            state={Boolean(busy) ? "busy" : "idle"}
            disabled={!hasWords}
            icon={<KeyRound aria-hidden="true" size={16} />}
          >
            {messages.devices.enableAdmin}
          </HubButton>
        </>
      }
    >
      <form id={formId} noValidate data-scope="dialog" data-part="form" onSubmit={(event) => void submit(event)}
        className="hub-has-scope hub-scope-dialog hub-has-part hub-part-form"
      >
        <p>{messages.devices.adminSeedExplanation}</p>
        <fieldset data-scope="admin-seed" data-part="root" aria-describedby={errorCode === null ? undefined : "admin-enable-error"}
          className="hub-has-scope hub-scope-admin-seed hub-has-part hub-part-root"
        >
          <legend data-scope="admin-seed" data-part="legend" data-type="section-label"
            className="hub-has-scope hub-scope-admin-seed hub-has-part hub-part-legend"
          >
            <span>{messages.devices.seedWords}</span>
            <HubIconButton label={messages.devices.showSeedWords} pressed={revealed}
              icon={revealed ? <EyeOff /> : <Eye />} onPointerDown={event => event.preventDefault()}
              onClick={() => setRevealed(value => !value)} />
          </legend>
          <ol data-scope="admin-seed" data-part="grid" data-count={words.length}
            className="hub-has-scope hub-scope-admin-seed hub-has-part hub-part-grid"
          >
            {words.map((word, index) => (
              <li key={index} data-scope="admin-seed" data-part="cell"
                className="hub-has-scope hub-scope-admin-seed hub-has-part hub-part-cell"
              >
                <span data-scope="admin-seed" data-part="index" data-type="micro" aria-hidden="true"
                  className="hub-has-scope hub-scope-admin-seed hub-has-part hub-part-index"
                >
                  {index + 1}
                </span>
                <HubSecretField
                  ref={(node) => {
                    fields.current[index] = node;
                  }}
                  value={word}
                  revealed={revealed}
                  revealControl={false}
                  onRevealedChange={setRevealed}
                  revealLabel={messages.devices.showSeedWords}
                  aria-label={messages.devices.seedWordN(index + 1)}
                  data-hub-initial-focus={index === 0 ? "" : undefined}
                  onChange={(event) => setWordAt(index, event.target.value)}
                  onPaste={(event) => onPaste(index, event)}
                />
              </li>
            ))}
          </ol>
        </fieldset>
      </form>
    </HubDialog>
    {password.prompt}
    </>
  );
}
