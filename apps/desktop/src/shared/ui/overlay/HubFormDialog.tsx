// Form dialog preset (design-system 7.4): a `noValidate` form inside
// `HubDialog`. Submitting runs `onSubmit` with the submit button busy and the
// dialog locked; a returned `{ ok: false, message }` shows in the feedback
// slot. A dirty form's dismissal (Escape, backdrop, close, Cancel) asks
// "Discard changes?" at depth 2 first. Utility Layer modals keep calling
// `beginModalAsyncOperation` inside their own `onSubmit`.

import { useId, useRef, useState, type FormEvent, type ReactNode } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton } from "../primitive/HubButton";
import { HubDialog, type HubDialogProps } from "./HubDialog";
import { useConfirm } from "./useConfirm";
import { mobileHaptic } from "../../../mobile/mobileHaptic";

export type FormSubmitResult = void | { ok: true } | { ok: false; message: string };

export interface HubFormDialogProps extends Omit<HubDialogProps, "footer" | "role" | "closeLabel" | "dismissLocked"> {
  onSubmit(): FormSubmitResult | Promise<FormSubmitResult>;
  /** Unsaved changes: dismissal asks to discard them first. */
  dirty?: boolean;
  submitLabel: string;
  /** Default: the common catalog's Cancel. */
  cancelLabel?: string;
  /** Default: the common catalog's Close. */
  closeLabel?: string;
  /** Work the owner runs itself (the submit button shows busy and the dialog locks). */
  busy?: boolean;
  submitDisabled?: boolean;
  submitTone?: "primary" | "danger";
  /** More actions at the footer's start, after Cancel. */
  secondaryActions?: ReactNode;
}

export function HubFormDialog({
  onSubmit,
  dirty = false,
  submitLabel,
  cancelLabel,
  closeLabel,
  busy = false,
  submitDisabled = false,
  submitTone = "primary",
  secondaryActions,
  onClose,
  feedback,
  children,
  open,
  ...dialog
}: HubFormDialogProps) {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const [submitting, setSubmitting] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const generation = useRef(0);
  const formId = useId();
  const working = busy || submitting;
  const openRef = useRef(open);
  openRef.current = open;

  // A dialog that already closed (it is playing its exit) takes no second
  // submit and asks nothing about discarding.
  async function requestClose() {
    if (working || !openRef.current) return;
    if (!dirty) {
      onClose();
      return;
    }
    const result = await confirm({
      title: messages.common.dialog.discardTitle,
      description: messages.common.dialog.discardDescription,
      confirmLabel: messages.common.dialog.discard,
      cancelLabel: messages.common.dialog.keepEditing,
      tone: "danger",
    });
    if (result.status === "confirmed" && openRef.current) onClose();
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    // The dialog's form is its own: a React submit bubbles through the portal to a form the dialog
    // was opened from, and would submit that one too.
    event.stopPropagation();
    if (working || submitDisabled || !openRef.current) return;
    generation.current += 1;
    const current = generation.current;
    setFailure(null);
    setSubmitting(true);
    try {
      const result = await onSubmit();
      if (generation.current !== current) return;
      if (result !== undefined && !result.ok) { mobileHaptic("error"); setFailure(result.message); }
    } finally {
      if (generation.current === current) setSubmitting(false);
    }
  }

  return (
    <HubDialog
      {...dialog}
      open={open}
      onClose={() => void requestClose()}
      closeLabel={closeLabel ?? messages.common.close}
      dismissLocked={working}
      busy={working}
      feedback={
        <>
          {feedback}
          {failure !== null && (
            <p data-scope="dialog" data-part="feedback-notice" data-tone="danger"
              className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
            >
              {failure}
            </p>
          )}
        </>
      }
      footer={
        <>
          <div data-scope="dialog" data-part="footer-secondary"
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer-secondary"
          >
            <HubButton type="button" variant="secondary" disabled={working} onClick={() => void requestClose()}>
              {cancelLabel ?? messages.common.cancel}
            </HubButton>
            {secondaryActions}
          </div>
          <HubButton
            type="submit"
            form={formId}
            variant={submitTone}
            state={Boolean(working) ? "busy" : "idle"}
            disabled={submitDisabled}
          >
            {submitLabel}
          </HubButton>
        </>
      }
    >
      <form
        id={formId}
        noValidate
        data-scope="dialog"
        data-part="form"
        onSubmit={(event) => void submit(event)}
        className="hub-has-scope hub-scope-dialog hub-has-part hub-part-form"
      >
        {children}
      </form>
    </HubDialog>
  );
}
