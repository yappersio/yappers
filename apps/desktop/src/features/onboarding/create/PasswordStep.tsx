// Onboarding's optional password step (test round 1, T30), between choosing to create or import an
// account and creating or importing it -- the password seals the new device's keys from the start,
// so it is chosen first. "Protect this app with a password": skippable, with the same fields and
// strength hint as Settings, and a plain warning that a forgotten password means restoring from the
// recovery words. A refusal from the backend comes back to this card, where it can be fixed.
//
// One submission at a time; the two passwords are cleared once they have been sent.

import { ArrowRight, Download } from "lucide-react";
import { useEffect, useRef, useState, type FormEvent } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../../shared/ui/primitive/HubCallout";
import { isAndroidRuntime, isMobileRuntime } from "../../../shared/platform/mobileRuntime";
import { passwordProblem } from "../../lock/lockModel";
import { NewPasswordFields } from "../../lock/PasswordFields";
import { OnboardingCard, type OnboardingPath } from "../OnboardingCard";
import { decidePasswordStep, passwordStepError } from "./passwordStepModel";

export interface PasswordStepProps {
  /** Which journey this step belongs to: create continues to the recovery words, import imports. */
  path: Extract<OnboardingPath, "create" | "import">;
  /**
   * Creates or imports the account with `password`, or without it (`null`, the step skipped);
   * resolves the code of a failure, else `null`.
   */
  onSubmit(password: string | null): Promise<string | null>;
  onBack(): void;
}

export function PasswordStep({ path, onSubmit, onBack }: PasswordStepProps) {
  const { messages } = useI18n();
  const text = messages.lock;
  const copy = messages.onboarding;
  const passwordRequired = isMobileRuntime() && !isAndroidRuntime();
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [touched, setTouched] = useState(false);
  const [pending, setPending] = useState<"password" | "skip" | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [emptyTold, setEmptyTold] = useState(false);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  async function send(chosen: string | null) {
    if (pending !== null) return;
    setPending(chosen === null ? "skip" : "password");
    setErrorCode(null);
    const code = await onSubmit(chosen);
    if (!mounted.current) return;
    setPending(null);
    setErrorCode(code);
    if (chosen !== null) {
      setPassword("");
      setRepeat("");
      setTouched(false);
    }
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    setTouched(true);
    const decision = decidePasswordStep(password, repeat);
    if (decision.kind === "send") void send(decision.password);
    else if (decision.problem === "empty") setEmptyTold(true);
  }

  const problem = passwordProblem(password);
  const mismatch = touched && repeat.length > 0 && repeat !== password;
  const busy = pending !== null;
  const continueLabel = path === "create" ? copy.continue : copy.import;
  const error =
    errorCode !== null
      ? passwordStepError(text, copy, errorCode)
      : emptyTold && problem === "empty"
        ? text.onboarding.emptyHint
        : null;

  return (
    <OnboardingCard
      step="password"
      path={path}
      title={text.onboarding.title}
      lead={
        <>
          <p>{passwordRequired ? copy.mobilePasswordLead : text.onboarding.lead}</p>
          <p data-type="caption">
            {passwordRequired ? copy.mobilePasswordLater : text.onboarding.laterNote}
          </p>
        </>
      }
      back={{ label: messages.common.back, onBack, disabled: busy }}
      onSubmit={submit}
      feedback={
        error === null ? undefined : (
          <ul data-scope="onboarding" data-part="errors" role="alert"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-errors"
          >
            <li data-type="caption">{error}</li>
          </ul>
        )
      }
      feedbackLines={2}
      actions={
        <>
          {!passwordRequired ? (
            <HubButton disabled={busy && pending !== "skip"} busy={pending === "skip"} onClick={() => void send(null)}>
              {text.onboarding.skip}
            </HubButton>
          ) : null}
          <HubButton
            type="submit"
            variant="primary"
            size="lg"
            busy={pending === "password"}
            disabled={busy && pending !== "password"}
            icon={
              path === "create" ? (
                <ArrowRight aria-hidden="true" size={18} />
              ) : (
                <Download aria-hidden="true" size={18} />
              )
            }
          >
            {continueLabel}
          </HubButton>
        </>
      }
    >
      <NewPasswordFields
        password={password}
        repeat={repeat}
        onPasswordChange={(value) => {
          setPassword(value);
          setEmptyTold(false);
          setErrorCode(null);
        }}
        onRepeatChange={(value) => {
          setRepeat(value);
          setErrorCode(null);
        }}
        onRepeatBlur={() => setTouched(true)}
        mismatch={mismatch}
        passwordError={problem === "too_long" ? text.refusal("app_password_too_long") : null}
        disabled={busy}
        autoFocus
      />
      <HubCallout tone="warning" title={text.fields.forgotTitle}>
        {text.fields.forgot}
      </HubCallout>
    </OnboardingCard>
  );
}
