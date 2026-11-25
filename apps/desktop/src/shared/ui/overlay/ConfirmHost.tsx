// The one confirmation host (design-system 7.5), in the Utility Layer. It
// shows the queue's head as an alert dialog (at depth 2 over an open
// dialog). An `action` runs while the dialog stays open: the confirm button
// is busy, Escape, the backdrop and Cancel are locked, a failure shows in
// the feedback slot and the button returns to idle; success closes with
// `confirmed`. A stale target closes it with `invalidated` and a toast. The
// host going away resolves every waiting request `cancelled`.

import { useEffect, useRef, useState, useSyncExternalStore } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { commandErrorCode } from "../../../bridge/commandErrors";
import { commandErrorMessage } from "../../../i18n/commandErrors";
import { HubButton } from "../primitive/HubButton";
import { HubField } from "../primitive/HubField";
import { HubTextField } from "../primitive/HubTextField";
import { HubSecretField } from "../primitive/HubSecretField";
import { confirmInitialFocus, typedTextMatches, type QueuedConfirm } from "./confirmQueue";
import { HubDialog } from "./HubDialog";
import { toast } from "./toast";
import { confirmQueue } from "./useConfirm";

export interface ConfirmHostProps {
  /**
   * Subscribes to the stores a request's target can go stale in (the
   * canonical snapshot, the Space queries); the host re-checks
   * `target.isCurrent()` on every change.
   */
  subscribeInvalidation?(listener: () => void): () => void;
  /** `false`: a static specimen (galleries): the head rendered in place. */
  portal?: boolean;
}

export function ConfirmHost({ subscribeInvalidation, portal = true }: ConfirmHostProps) {
  const head = useSyncExternalStore(confirmQueue.subscribe, confirmQueue.head, confirmQueue.head);
  const last = useRef<QueuedConfirm | null>(null);
  if (head !== null) last.current = head;
  const shown = head ?? last.current;

  // Unmounting resolves every waiting request `cancelled`.
  useEffect(() => () => confirmQueue.drain(), []);

  if (shown === null) return null;
  return (
    <ConfirmDialog
      key={shown.id}
      entry={shown}
      open={head !== null && head.id === shown.id}
      subscribeInvalidation={subscribeInvalidation}
      portal={portal}
    />
  );
}

function ConfirmDialog({
  entry,
  open,
  subscribeInvalidation,
  portal,
}: {
  entry: QueuedConfirm;
  open: boolean;
  subscribeInvalidation?(listener: () => void): () => void;
  portal: boolean;
}) {
  const { messages, locale } = useI18n();
  const { request } = entry;
  const [typed, setTyped] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusyState] = useState(false);
  /** An action in flight owns the outcome: store changes it causes never invalidate it. */
  const busyRef = useRef(false);
  const [failure, setFailure] = useState<string | null>(null);
  const controller = useRef<AbortController | null>(null);
  const cancelRef = useRef<HTMLButtonElement | null>(null);
  const confirmRef = useRef<HTMLButtonElement | null>(null);
  const fieldRef = useRef<HTMLInputElement | null>(null);
  const danger = request.tone === "danger";
  const typedOk = request.typeToConfirm === undefined || typedTextMatches(typed, request.typeToConfirm.expected);

  function setBusy(next: boolean) {
    busyRef.current = next;
    setBusyState(next);
  }

  function settle(result: Parameters<QueuedConfirm["settle"]>[0]) {
    setPassword("");
    controller.current?.abort();
    confirmQueue.settle(entry.id, result);
  }

  /** Closes with `invalidated` when the target went stale, and says why (after the dialog left). */
  function invalidateIfStale(): boolean {
    const target = request.target;
    if (target === undefined || target.isCurrent()) return false;
    settle({ status: "invalidated" });
    toast.show({ tone: "info", title: target.invalidatedMessage ?? messages.common.confirm.invalidated });
    return true;
  }

  // A target that goes stale while the user decides closes the dialog; while
  // an action runs, its result decides instead.
  useEffect(() => {
    if (!open || request.target === undefined || subscribeInvalidation === undefined) return;
    const check = () => {
      if (!busyRef.current) invalidateIfStale();
    };
    check();
    return subscribeInvalidation(check);
  }, [open]);

  useEffect(() => () => controller.current?.abort(), []);

  async function confirm() {
    if (busyRef.current || !typedOk || (request.password !== undefined && !password)) return;
    if (invalidateIfStale()) return;
    if (request.action === undefined) {
      settle({ status: "confirmed" });
      return;
    }
    const abort = new AbortController();
    controller.current = abort;
    setBusy(true);
    setFailure(null);
    const result = await request.action(abort.signal, request.password === undefined ? undefined : password).catch(
      (error: unknown): { ok: false; message: string } => ({ ok: false, message: commandErrorMessage(locale, commandErrorCode(error)) }),
    );
    if (abort.signal.aborted) return;
    controller.current = null;
    setBusy(false);
    if (result.ok) settle({ status: "confirmed", value: result.value });
    else if (!invalidateIfStale()) setFailure(result.message);
  }

  const focusFirst =
    request.typeToConfirm !== undefined ? fieldRef : confirmInitialFocus(request) === "cancel" ? cancelRef : confirmRef;

  return (
    <HubDialog
      open={open}
      onClose={() => {
        if (!busy) settle({ status: "cancelled" });
      }}
      role="alertdialog"
      size="sm"
      title={request.title}
      titleWrap={request.titleWrap}
      description={request.description}
      closeLabel={messages.common.close}
      dismissLocked={busy}
      busy={busy}
      initialFocus={focusFirst}
      portal={portal}
      contentProps={{ "data-tone": danger ? "danger" : "neutral", "data-confirm-dialog": "" }}
      feedback={
        failure === null ? null : (
          <p data-scope="dialog" data-part="feedback-notice" data-tone="danger"
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
          >
            {failure}
          </p>
        )
      }
      footer={
        <>
          <div data-scope="dialog" data-part="footer-secondary"
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer-secondary"
          >
            <HubButton
              ref={cancelRef}
              type="button"
              variant="secondary"
              disabled={busy}
              data-least-destructive=""
              onClick={() => settle({ status: "cancelled" })}
            >
              {request.cancelLabel ?? messages.common.cancel}
            </HubButton>
          </div>
          <HubButton
            ref={confirmRef}
            data-confirm-action="confirm"
            type="button"
            variant={danger ? "danger" : "primary"}
            state={Boolean(busy) ? "busy" : "idle"}
            disabled={!typedOk || (request.password !== undefined && !password)}
            onClick={() => void confirm()}
          >
            {request.confirmLabel}
          </HubButton>
        </>
      }
    >
      {request.password !== undefined && (
        <HubField label={request.password.label}>
          <HubSecretField value={password} readOnly={busy} autoComplete="current-password"
            maxLength={1024} revealLabel={request.password.revealLabel}
            onChange={(event) => setPassword(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") { event.preventDefault(); void confirm(); }
            }} />
        </HubField>
      )}
      {request.details !== undefined && (
        <div data-scope="confirm" data-part="details"
          className="hub-has-scope hub-scope-confirm hub-has-part hub-part-details"
        >
          {request.details}
        </div>
      )}
      {request.typeToConfirm !== undefined && (
        <HubField label={request.typeToConfirm.prompt}>
          <HubTextField
            ref={fieldRef}
            value={typed}
            readOnly={busy}
            onChange={(event) => setTyped(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && typedOk) {
                event.preventDefault();
                void confirm();
              }
            }}
          />
        </HubField>
      )}
    </HubDialog>
  );
}
