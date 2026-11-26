// The three forms of Settings > Privacy > App password (test round 1, T30): set, change and remove.
// Each keeps its own fields, sends nothing the flow (`appPasswordFlow.ts`) finds wrong, and shows
// what a refusal says under the form; a wrong or backed-off password names the wait and counts it
// down, and the button waits with it. A password field is cleared as soon as the backend answered,
// and the words never contain a password.

import { useState, type FormEvent } from "react";

import type { AppLockRefusal } from "../../bridge/appLockBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { SettingsResult } from "../settings/SettingsPage";
import type { FlowResult, PasswordFormProblem } from "./appPasswordFlow";
import { backoffRemainingMs, refusalText } from "./lockModel";
import { appPasswordFlow } from "./lockRuntime";
import { NewPasswordFields } from "./PasswordFields";
import { useWaitMs } from "./useWaitMs";

type Outcome =
  | { kind: "problem"; problem: PasswordFormProblem }
  | { kind: "refused"; refusal: AppLockRefusal };

/** The line a form's own check earns. */
export function problemText(text: MessageCatalog["lock"], problem: PasswordFormProblem): string {
  switch (problem) {
    case "empty":
      return text.refusal("app_password_empty");
    case "too_long":
      return text.refusal("app_password_too_long");
    case "current_required":
      return text.refusal("app_password_current_required");
    case "mismatch":
      return text.fields.mismatch;
    case "same":
      return text.fields.same;
    case "stale":
      return text.settings.staleForm;
  }
}

/** What an outcome says at `now`: a refusal names the wait that is left. */
export function outcomeText(text: MessageCatalog["lock"], outcome: Outcome, now: number): string {
  if (outcome.kind === "problem") return problemText(text, outcome.problem);
  return refusalText(text, outcome.refusal, backoffRemainingMs(outcome.refusal.retryAtMs, now));
}

/** What a flow result leaves on the form: nothing to show for done, cancelled and busy. */
export function outcomeOf(result: FlowResult): Outcome | null {
  if (result.kind === "invalid") return { kind: "problem", problem: result.problem };
  if (result.kind === "refused") return { kind: "refused", refusal: result.refusal };
  return null;
}

interface Shown {
  outcome: Outcome;
  /** What assistive technology is told: the words when the outcome came, not each second after. */
  announced: string;
}

/** A form's outcome and the wait its refusal started, ticking. */
function useOutcome() {
  const { messages } = useI18n();
  const [shown, setShown] = useState<Shown | null>(null);
  const waitMs = useWaitMs(
    shown?.outcome.kind === "refused" ? shown.outcome.refusal.retryAtMs : null,
  );
  return {
    waitMs,
    line: shown === null ? null : outcomeText(messages.lock, shown.outcome, Date.now()),
    announced: shown?.announced ?? null,
    show(outcome: Outcome | null) {
      setShown(
        outcome === null
          ? null
          : { outcome, announced: outcomeText(messages.lock, outcome, Date.now()) },
      );
    },
  };
}

/** The form's error line: read out once, drawn with the countdown ticking. */
function OutcomeLine({ line, announced }: { line: string | null; announced: string | null }) {
  if (line === null) return null;
  return (
    <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
      <HubVisuallyHidden>{announced}</HubVisuallyHidden>
      <span aria-hidden="true">{line}</span>
    </SettingsResult>
  );
}

export function SetPasswordForm({ onDone }: { onDone(message: string): void }) {
  const { messages } = useI18n();
  const text = messages.lock;
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [touched, setTouched] = useState(false);
  const [pending, setPending] = useState(false);
  const outcome = useOutcome();

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (pending || outcome.waitMs > 0) return;
    setTouched(true);
    setPending(true);
    const result = await appPasswordFlow.setPassword({ next: password, repeat });
    setPending(false);
    outcome.show(outcomeOf(result));
    if (result.kind === "done") {
      setPassword("");
      setRepeat("");
      onDone(text.settings.setDone);
    }
  }

  return (
    <form noValidate onSubmit={(event) => void submit(event)} data-scope="app-password" data-part="form"
      className="hub-has-scope hub-scope-app-password hub-has-part hub-part-form"
    >
      <NewPasswordFields
        password={password}
        repeat={repeat}
        onPasswordChange={(value) => {
          setPassword(value);
          outcome.show(null);
        }}
        onRepeatChange={(value) => {
          setRepeat(value);
          outcome.show(null);
        }}
        onRepeatBlur={() => setTouched(true)}
        mismatch={touched && repeat.length > 0 && repeat !== password}
        disabled={pending}
      />
      <OutcomeLine line={outcome.line} announced={outcome.announced} />
      <div data-scope="app-password" data-part="actions"
        className="hub-has-scope hub-scope-app-password hub-has-part hub-part-actions"
      >
        <HubButton type="submit" variant="primary" state={Boolean(pending) ? "busy" : "idle"} disabled={outcome.waitMs > 0}>
          {text.settings.setAction}
        </HubButton>
      </div>
    </form>
  );
}

export function ChangePasswordForm({ onDone }: { onDone(message: string): void }) {
  const { messages } = useI18n();
  const text = messages.lock;
  const [current, setCurrent] = useState("");
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [touched, setTouched] = useState(false);
  const [pending, setPending] = useState(false);
  const outcome = useOutcome();

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (pending || outcome.waitMs > 0) return;
    setTouched(true);
    setPending(true);
    const result = await appPasswordFlow.changePassword({ current, next: password, repeat });
    setPending(false);
    outcome.show(outcomeOf(result));
    // The current password is cleared once the backend has answered; the new one stays to fix.
    if (result.kind === "refused" || result.kind === "done") setCurrent("");
    if (result.kind === "done") {
      setPassword("");
      setRepeat("");
      setTouched(false);
      onDone(text.settings.changeDone);
    }
  }

  return (
    <form noValidate onSubmit={(event) => void submit(event)} data-scope="app-password" data-part="form"
      className="hub-has-scope hub-scope-app-password hub-has-part hub-part-form"
    >
      <HubField label={text.fields.currentLabel} messageLines={1}>
        <HubSecretField
          value={current}
          revealLabel={text.fields.showPassword}
          autoComplete="off"
          disabled={pending}
          onChange={(event) => {
            setCurrent(event.target.value);
            outcome.show(null);
          }}
        />
      </HubField>
      <NewPasswordFields
        password={password}
        repeat={repeat}
        onPasswordChange={(value) => {
          setPassword(value);
          outcome.show(null);
        }}
        onRepeatChange={(value) => {
          setRepeat(value);
          outcome.show(null);
        }}
        onRepeatBlur={() => setTouched(true)}
        mismatch={touched && repeat.length > 0 && repeat !== password}
        disabled={pending}
      />
      <OutcomeLine line={outcome.line} announced={outcome.announced} />
      <div data-scope="app-password" data-part="actions"
        className="hub-has-scope hub-scope-app-password hub-has-part hub-part-actions"
      >
        <HubButton type="submit" variant="primary" state={Boolean(pending) ? "busy" : "idle"} disabled={outcome.waitMs > 0}>
          {text.settings.changeAction}
        </HubButton>
      </div>
    </form>
  );
}

export function RemovePasswordForm({ onDone }: { onDone(message: string): void }) {
  const { messages } = useI18n();
  const text = messages.lock;
  const [current, setCurrent] = useState("");
  const [pending, setPending] = useState(false);
  const outcome = useOutcome();

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (pending || outcome.waitMs > 0) return;
    setPending(true);
    const result = await appPasswordFlow.removePassword({ current });
    setPending(false);
    outcome.show(outcomeOf(result));
    if (result.kind === "refused" || result.kind === "done") setCurrent("");
    if (result.kind === "done") onDone(text.settings.removeDone);
  }

  return (
    <form noValidate onSubmit={(event) => void submit(event)} data-scope="app-password" data-part="form"
      className="hub-has-scope hub-scope-app-password hub-has-part hub-part-form"
    >
      <HubField label={text.fields.currentLabel} messageLines={1}>
        <HubSecretField
          value={current}
          revealLabel={text.fields.showPassword}
          autoComplete="off"
          disabled={pending}
          onChange={(event) => {
            setCurrent(event.target.value);
            outcome.show(null);
          }}
        />
      </HubField>
      <OutcomeLine line={outcome.line} announced={outcome.announced} />
      <div data-scope="app-password" data-part="actions"
        className="hub-has-scope hub-scope-app-password hub-has-part hub-part-actions"
      >
        <HubButton type="submit" variant="danger" state={Boolean(pending) ? "busy" : "idle"} disabled={outcome.waitMs > 0}>
          {text.settings.removeAction}
        </HubButton>
      </div>
    </form>
  );
}
