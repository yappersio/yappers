// The dialog behind each switch and Change button of Settings > Privacy > Panic and deadhand (test
// round 1, T44): turn a trigger on, change it, or turn it off. Every change asks for the app
// password; turning on asks for the recovery check first (`RecoveryProofFields`); the trigger's own
// value is the shortcut (recorded from a key press), the duress password (twice), or the period.
// Submitting runs the flow (`deadhandFlow.ts`), which asks through the shared confirm before it arms
// or clears anything. What the flow finds wrong, or the backend refuses, shows in the dialog's
// feedback line, a wrong password with its wait counting down; the password is cleared as soon as the
// backend answered, and the words never contain a password.

import { useState } from "react";

import type { AppLockRefusal } from "../../bridge/appLockBridge";
import { DEADHAND_INACTIVITY_DAYS, type DeadhandStatus } from "../../bridge/deadhandBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { HubShortcutRecorder } from "../../shared/ui/primitive/HubShortcutRecorder";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { useWaitMs } from "../lock/useWaitMs";
import { formTouched, initialForm, proofOf, requestOf, type DeadhandForm } from "./deadhandForm";
import {
  captureShortcut,
  refusalLine,
  shortcutKeys,
  type DeadhandMode,
  type DeadhandProblem,
  type DeadhandTrigger,
} from "./deadhandModel";
import { deadhandFlow } from "./deadhandRuntime";
import { RecoveryProofFields } from "./RecoveryProofFields";

/** What the dialog last found wrong or was refused with. */
export type DialogOutcome =
  | { kind: "problem"; problem: DeadhandProblem }
  | { kind: "refused"; refusal: AppLockRefusal };

export interface DeadhandDialogViewProps {
  open: boolean;
  trigger: DeadhandTrigger;
  mode: DeadhandMode;
  form: DeadhandForm;
  recoveryWordsAvailable: boolean;
  /** The outcome as words, and the same for assistive technology (read out once, not each second). */
  outcome: { line: string; announced: string } | null;
  /** The wait a wrong password started, in milliseconds; the submit button waits with it. */
  waitMs: number;
  /** The line under the shortcut recorder: the last key press that could not be one. */
  shortcutProblem: string | null;
  onChange(form: DeadhandForm): void;
  /** A key press the recorder heard; `false` keeps it listening. */
  onCaptureKey(event: KeyboardEvent): boolean;
  onSubmit(): Promise<FormSubmitResult>;
  onClose(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
}

export function DeadhandDialogView({
  open,
  trigger,
  mode,
  form,
  recoveryWordsAvailable,
  outcome,
  waitMs,
  shortcutProblem,
  onChange,
  onCaptureKey,
  onSubmit,
  onClose,
  portal,
}: DeadhandDialogViewProps) {
  const { messages } = useI18n();
  const text = messages.deadhand.dialog;
  const settings = messages.deadhand.settings;
  const arming = mode !== "off";
  const periods: SelectOption[] = DEADHAND_INACTIVITY_DAYS.map((days) => ({
    value: String(days),
    label: settings.inactivityOption(days),
  }));
  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={text.title(trigger, mode)}
      description={text.lead(trigger, mode)}
      size="md"
      contentProps={{ "data-mobile-page": "" }}
      dirty={formTouched(form)}
      submitLabel={text.submit(mode)}
      submitTone={mode === "on" ? "danger" : "primary"}
      submitDisabled={waitMs > 0}
      feedback={
        outcome === null ? null : (
          <p data-scope="dialog" data-part="feedback-notice" data-tone="danger" role="alert"
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
          >
            <HubVisuallyHidden>{outcome.announced}</HubVisuallyHidden>
            <span aria-hidden="true">{outcome.line}</span>
          </p>
        )
      }
      onSubmit={onSubmit}
      portal={portal}
    >
      <div data-scope="deadhand" data-part="dialog-body"
        className="hub-has-scope hub-scope-deadhand hub-has-part hub-part-dialog-body"
      >
        {arming && trigger === "panic" && (
          <HubField
            label={text.shortcutLabel}
            description={text.shortcutHint}
            error={shortcutProblem}
            messageLines={2}
          >
            <HubShortcutRecorder
              value={form.shortcut === null ? null : shortcutKeys(form.shortcut, messages.voice)}
              recordLabel={text.shortcutRecord}
              listeningLabel={text.shortcutRecording}
              clearLabel={messages.voice.clearKey}
              onCapture={onCaptureKey}
            />
          </HubField>
        )}
        {arming && trigger === "duress" && (
          <>
            <HubField label={text.duressLabel} messageLines={1}>
              <HubSecretField
                value={form.duress}
                revealLabel={text.showPassword}
                autoComplete="off"
                onChange={(event) => onChange({ ...form, duress: event.target.value })}
              />
            </HubField>
            <HubField
              label={text.duressRepeatLabel}
              error={
                form.repeat.length > 0 && form.repeat !== form.duress
                  ? messages.deadhand.problem("duress_mismatch")
                  : null
              }
              messageLines={1}
            >
              <HubSecretField
                value={form.repeat}
                revealLabel={text.showPassword}
                autoComplete="off"
                onChange={(event) => onChange({ ...form, repeat: event.target.value })}
              />
            </HubField>
          </>
        )}
        {arming && trigger === "inactivity" && (
          <HubSelect
            label={text.periodLabel}
            value={String(form.days)}
            options={periods}
            placeholder={text.periodLabel}
            onValueChange={(value) => {
              const days = DEADHAND_INACTIVITY_DAYS.find((candidate) => String(candidate) === value);
              if (days !== undefined) onChange({ ...form, days });
            }}
          />
        )}
        {mode === "on" && (
          <RecoveryProofFields
            mode={form.proofMode}
            wordsAvailable={recoveryWordsAvailable}
            positions={form.positions}
            words={form.words}
            disabled={false}
            onWordChange={(index, value) => {
              const words: [string, string, string] = [form.words[0], form.words[1], form.words[2]];
              words[index] = value;
              onChange({ ...form, words });
            }}
            onModeChange={(proofMode) => onChange({ ...form, proofMode })}
          />
        )}
        <HubField
          label={text.appPasswordLabel}
          description={text.appPasswordHint}
          messageLines={1}
        >
          <HubSecretField
            value={form.password}
            revealLabel={text.showPassword}
            autoComplete="off"
            onChange={(event) => onChange({ ...form, password: event.target.value })}
          />
        </HubField>
      </div>
    </HubFormDialog>
  );
}

interface Shown {
  outcome: DialogOutcome;
  /** What assistive technology is told: the words when the outcome came, not each second after. */
  announced: string;
}

/**
 * The dialog on the real app. Mount it with a fresh `key` for each opening, so every opening starts
 * with an empty form and new words to ask for.
 */
export function DeadhandDialog({
  status,
  trigger,
  mode,
  open,
  onClose,
  onDone,
}: {
  status: DeadhandStatus;
  trigger: DeadhandTrigger;
  mode: DeadhandMode;
  open: boolean;
  onClose(): void;
  onDone(message: string): void;
}) {
  const { messages } = useI18n();
  const [form, setForm] = useState(() => initialForm(status));
  const [shown, setShown] = useState<Shown | null>(null);
  const [shortcutProblem, setShortcutProblem] = useState<string | null>(null);
  const waitMs = useWaitMs(
    shown?.outcome.kind === "refused" ? shown.outcome.refusal.retryAtMs : null,
  );

  const lineOf = (outcome: DialogOutcome): string =>
    outcome.kind === "problem"
      ? messages.deadhand.problem(outcome.problem)
      : refusalLine(messages.deadhand, messages.lock, outcome.refusal, Date.now());

  function show(outcome: DialogOutcome | null) {
    setShown(outcome === null ? null : { outcome, announced: lineOf(outcome) });
  }

  async function submit(): Promise<FormSubmitResult> {
    if (waitMs > 0) return undefined;
    const result = await deadhandFlow.submit({
      request: requestOf(trigger, mode, form),
      password: form.password,
      proof: proofOf(mode, form),
    });
    switch (result.kind) {
      case "done":
        onDone(messages.deadhand.settings.done(trigger, result.mode));
        onClose();
        return { ok: true };
      case "invalid":
        show({ kind: "problem", problem: result.problem });
        return undefined;
      case "refused":
        // The password is cleared once the backend has answered; the rest stays to fix.
        setForm((current) => ({ ...current, password: "" }));
        show({ kind: "refused", refusal: result.refusal });
        return undefined;
      case "cancelled":
      case "busy":
        return undefined;
    }
  }

  return (
    <DeadhandDialogView
      open={open}
      trigger={trigger}
      mode={mode}
      form={form}
      recoveryWordsAvailable={status.recoveryWordsAvailable}
      outcome={
        shown === null
          ? null
          : { line: lineOf(shown.outcome), announced: shown.announced }
      }
      waitMs={waitMs}
      shortcutProblem={shortcutProblem}
      onChange={(next) => {
        setForm(next);
        setShown(null);
      }}
      onCaptureKey={(event) => {
        const capture = captureShortcut(event);
        if (!capture.ok) {
          setShortcutProblem(
            capture.problem === "no_modifier" ? messages.deadhand.dialog.shortcutNeedsModifier : null,
          );
          return false;
        }
        setShortcutProblem(null);
        setForm((current) => ({ ...current, shortcut: capture.accelerator }));
        setShown(null);
        return true;
      }}
      onSubmit={submit}
      onClose={onClose}
    />
  );
}
