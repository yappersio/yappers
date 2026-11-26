// The panic prompt (test round 1, T44): what the panic shortcut opens, wherever Hub is -- in the lock
// layer, above the app and above its lock screen alike, in the look's own card (the onboarding card,
// so the paper sheet, ink panel, framed board or terminal panel of each experience, as the lock screen
// wears it) with the danger tone on top. It says in plain words what is lost, asks for the app
// password and nothing else, and wipes when the password is right; the password is the confirmation,
// since nothing of the app can be shown over it (the lock layer hides every layer root).
//
// A wrong password does not wipe: the prompt stays, keeps the refusal under the field and, while the
// backend backs the next entry off, counts the wait down (the same backoff the unlock prompt shares,
// so a wrong entry here counts there too). Escape and Cancel close it, unless a wipe is under way. The
// right password never answers: the window hides and Hub restarts, so the button stays busy. The
// duress password wipes here too, and the prompt cannot tell the two apart.

import { Eraser } from "lucide-react";
import { useEffect, useRef, useState, useSyncExternalStore, type Ref } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { useAppLockStore } from "../lock/appLockStore";
import { capsLockOn, latestRetryAt, passwordProblem, type UnlockNotice } from "../lock/lockModel";
import { useWaitMs } from "../lock/useWaitMs";
import { OnboardingCard } from "../onboarding/OnboardingCard";
import { panicNotice } from "./deadhandModel";
import { panicEntry, panicOpener } from "./deadhandRuntime";

export interface PanicPromptViewProps {
  password: string;
  onPasswordChange(value: string): void;
  onSubmit(): void;
  onCancel(): void;
  /** An entry is out: the wipe is under way, or the backend is checking the password. */
  pending: boolean;
  notice: UnlockNotice | null;
  /**
   * What assistive technology is told; changes only when a refusal comes, a wait ends or the wipe
   * starts. The id makes a repeated message a new one, so it is spoken again.
   */
  announcement: { text: string; id: number };
  capsLock: boolean;
  onCapsLock(on: boolean): void;
  inputRef?: Ref<HTMLInputElement>;
}

export function PanicPromptView({
  password,
  onPasswordChange,
  onSubmit,
  onCancel,
  pending,
  notice,
  announcement,
  capsLock,
  onCapsLock,
  inputRef,
}: PanicPromptViewProps) {
  const { messages } = useI18n();
  const text = messages.deadhand.panic;
  const lock = messages.lock;
  const waiting = notice !== null && notice.waitMs > 0;
  // A paste over the limit is told at once, and nothing is sent; an empty field is answered by the
  // entry itself ("Enter a password"), so pressing the button is never a silent nothing.
  const tooLong = passwordProblem(password) === "too_long";
  const error = tooLong ? lock.refusal("app_password_too_long") : (notice?.text ?? null);
  const canSubmit = !tooLong && !waiting && !pending;
  return (
    <>
      <OnboardingCard
        size="md"
        title={text.title}
        lead={<p>{text.lead}</p>}
        feedbackLines={0}
        onSubmit={(event) => {
          event.preventDefault();
          if (canSubmit) onSubmit();
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape" && !pending) {
            event.preventDefault();
            onCancel();
          }
        }}
        actions={
          <>
            <HubButton
              type="button"
              variant="secondary"
              size="lg"
              disabled={pending}
              onClick={onCancel}
            >
              {text.cancel}
            </HubButton>
            <HubButton
              type="submit"
              variant="danger"
              size="lg"
              state={Boolean(pending) ? "busy" : "idle"}
              disabled={!canSubmit}
              icon={<Eraser aria-hidden="true" size={18} />}
            >
              {text.wipe}
            </HubButton>
          </>
        }
      >
        <HubField label={text.passwordLabel} error={error} messageLines={2}>
          <HubSecretField
            ref={inputRef}
            value={password}
            revealLabel={lock.fields.showPassword}
            autoFocus
            disabled={pending}
            autoComplete="off"
            onChange={(event) => onPasswordChange(event.target.value)}
            onKeyDown={(event) => onCapsLock(capsLockOn(event.nativeEvent))}
            onKeyUp={(event) => onCapsLock(capsLockOn(event.nativeEvent))}
            onBlur={() => onCapsLock(false)}
          />
        </HubField>
        <p
          data-scope="lock"
          data-part="caps"
          data-state={capsLock ? "on" : "off"}
          data-type="caption"
          role="status" className="hub-has-scope hub-scope-lock hub-has-part hub-part-caps"
        >
          {capsLock ? lock.capsLock : ""}
        </p>
      </OnboardingCard>
      <HubVisuallyHidden
        as="div"
        role="status"
        aria-live="polite"
        data-scope="panic"
        data-part="announce" className="hub-has-scope hub-scope-panic hub-has-part hub-part-announce"
      >
        <span key={announcement.id}>{announcement.text}</span>
      </HubVisuallyHidden>
    </>
  );
}

/** The prompt on the real app: the backend's refusals and the password's backoff drive what it says. */
export function PanicPrompt() {
  const { messages } = useI18n();
  const entry = useSyncExternalStore(panicEntry.subscribe, panicEntry.getState, panicEntry.getState);
  const statusRetryAtMs = useAppLockStore((state) => state.status?.retryAtMs ?? null);
  const [password, setPassword] = useState("");
  const [capsLock, setCapsLock] = useState(false);
  const [announcement, setAnnouncement] = useState({ text: "", id: 0 });
  const announce = (message: string) =>
    setAnnouncement((current) => ({ text: message, id: current.id + 1 }));
  const input = useRef<HTMLInputElement>(null);
  const wasWaiting = useRef(false);

  // The notice reads the clock each time it renders; the wait's timer renders it again as the
  // countdown's second changes, and when it ends.
  const until = latestRetryAt(entry.problem?.retryAtMs ?? null, statusRetryAtMs);
  useWaitMs(until);
  const notice = panicNotice(
    messages.deadhand,
    messages.lock,
    entry.problem,
    statusRetryAtMs,
    Date.now(),
  );
  const waiting = (notice?.waitMs ?? 0) > 0;

  // A refusal is said once, with the wait it started, and so is the wait's end; the ticking
  // countdown itself is not read out. The start of a wipe is said too.
  const problem = entry.problem;
  const latest = useRef(notice);
  latest.current = notice;
  useEffect(() => {
    if (problem !== null) announce(latest.current?.text ?? "");
  }, [problem]);
  useEffect(() => {
    if (wasWaiting.current && !waiting) announce(messages.lock.waitOver);
    wasWaiting.current = waiting;
  }, [waiting, messages.lock.waitOver]);
  useEffect(() => {
    if (entry.pending) announce(messages.deadhand.panic.wiping);
  }, [entry.pending, messages.deadhand.panic.wiping]);

  // Each opening starts clean, and the field takes focus again after a refusal (the button had it).
  useEffect(() => {
    panicEntry.clearProblem();
  }, []);
  useEffect(() => {
    if (problem !== null) input.current?.focus();
  }, [problem]);

  async function submit() {
    const outcome = await panicEntry.submit(password, statusRetryAtMs);
    if (outcome === "refused") setPassword("");
  }

  return (
    <PanicPromptView
      password={password}
      onPasswordChange={(value) => {
        setPassword(value);
        panicEntry.clearProblem();
      }}
      onSubmit={() => void submit()}
      onCancel={() => panicOpener.close()}
      pending={entry.pending}
      notice={notice}
      announcement={announcement}
      capsLock={capsLock}
      onCapsLock={setCapsLock}
      inputRef={input}
    />
  );
}
