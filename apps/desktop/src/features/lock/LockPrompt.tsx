// The lock screen's card and the startup prompt (test round 1, T30): one card in the look's own
// dialect (the onboarding card, so the paper sheet, ink panel, framed board or terminal panel of
// each experience) holding the account's name and avatar at most, the password field and Unlock.
//
// A refused entry keeps its message under the field and, while the backend backs the next entry
// off, counts the wait down; nothing is sent until it ends. The field is cleared after every
// refusal, shows Caps Lock when it is on, and takes a paste as any password (over the limit it says
// so and sends nothing). A refusal and the wait's end are announced once, never per second.

import { Lock } from "lucide-react";
import {
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
  type Ref,
} from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import { lockSettingsStatus, unlockWithBiometric } from "../../bridge/lockSettingsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { loadAccounts, useAccounts } from "../accounts/accountsStore";
import { OnboardingCard } from "../onboarding/OnboardingCard";
import { LockAccountSwitch } from "./LockAccountSwitch";
import { useAppLockStore } from "./appLockStore";
import { LockCalls } from "./LockCalls";
import { LockClock } from "./LockClock";
import { LockIndicators } from "./LockIndicators";
import {
  capsLockOn,
  latestRetryAt,
  passwordProblem,
  unlockNotice,
  type UnlockNotice,
} from "./lockModel";
import { unlockController } from "./lockRuntime";
import { useWaitMs } from "./useWaitMs";

export interface LockAccount {
  accountId: string;
  /** `null` while the profile is unknown (or the account has none). */
  name: string | null;
}

export interface LockPromptViewProps {
  /** `sealed`: Hub just started and nothing connects yet; `locked`: it was locked while running. */
  kind: "sealed" | "locked";
  account: LockAccount | null;
  password: string;
  onPasswordChange(value: string): void;
  onSubmit(): void;
  pending: boolean;
  notice: UnlockNotice | null;
  /**
   * What assistive technology is told; changes only when a refusal comes or a wait ends. The id
   * makes a repeated message a new one, so it is spoken again.
   */
  announcement: { text: string; id: number };
  capsLock: boolean;
  onCapsLock(on: boolean): void;
  inputRef?: Ref<HTMLInputElement>;
  /** The clock and date, at the top of the card. */
  clock?: ReactNode;
  /** Quiet, content-free facts under the identity (#171); a runtime lock only. */
  ambient?: ReactNode;
  /** The calls a locked app still shows, above the card. */
  above?: ReactNode;
  /** A second way in beside Unlock (the phone's fingerprint), when there is one. */
  alternative?: ReactNode;
  /** Why that second way just ended (the lock covers the toasts, so it is said here). */
  alternativeNote?: string | null;
  /** The quiet way to another account; nothing until a second account exists. */
  switchAccount?: ReactNode;
}

export function LockPromptView({
  kind,
  account,
  password,
  onPasswordChange,
  onSubmit,
  pending,
  notice,
  announcement,
  capsLock,
  onCapsLock,
  inputRef,
  clock,
  ambient,
  above,
  alternative,
  alternativeNote = null,
  switchAccount,
}: LockPromptViewProps) {
  const { messages } = useI18n();
  const text = messages.lock;
  const waiting = notice !== null && notice.waitMs > 0;
  // A paste over the limit is told at once, and nothing is sent; an empty field is answered by the
  // entry itself ("Enter a password"), so pressing Unlock is never a silent nothing.
  const tooLong = passwordProblem(password) === "too_long";
  const error = tooLong ? text.refusal("app_password_too_long") : (notice?.text ?? alternativeNote);
  const canSubmit = !tooLong && !waiting && !pending;
  return (
    <>
      {above}
      <OnboardingCard
        size="md"
        title={kind === "sealed" ? text.startupTitle : text.lockedTitle}
        titleHidden
        hero={clock}
        feedbackLines={0}
        onSubmit={(event) => {
          event.preventDefault();
          if (canSubmit) onSubmit();
        }}
        actions={
          <>
            <HubButton
              type="submit"
              variant="primary"
              size="lg"
              state={Boolean(pending) ? "busy" : "idle"}
              disabled={!canSubmit}
              icon={<Lock aria-hidden="true" size={18} />}
            >
              {text.unlock}
            </HubButton>
            {alternative}
          </>
        }
      >
        <div data-scope="lock" data-part="identity" className="hub-has-scope hub-scope-lock hub-has-part hub-part-identity">
          {account === null ? (
            <span data-scope="lock" data-part="mark" aria-hidden="true" className="hub-has-scope hub-scope-lock hub-has-part hub-part-mark">
              <Lock size={26} />
            </span>
          ) : (
            <HubAvatar
              seed={account.accountId}
              name={account.name ?? ""}
              size="2xl"
              standalone={false}
            />
          )}
          <p
            data-scope="lock"
            data-part="name"
            data-type="author"
            data-truncate=""
            data-user-text={account?.name == null ? undefined : ""} className="hub-has-scope hub-scope-lock hub-has-part hub-part-name"
          >
            {account?.name ?? text.unnamedAccount}
          </p>
        </div>
        {ambient}
        <HubField label={text.passwordLabel} error={error} messageLines={2}>
          <HubSecretField
            ref={inputRef}
            value={password}
            revealLabel={text.fields.showPassword}
            autoFocus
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
          {capsLock ? text.capsLock : ""}
        </p>
      </OnboardingCard>
      <HubVisuallyHidden
        as="div"
        role="status"
        aria-live="polite"
        data-scope="lock"
        data-part="announce" className="hub-has-scope hub-scope-lock hub-has-part hub-part-announce"
      >
        <span key={announcement.id}>{announcement.text}</span>
      </HubVisuallyHidden>
      {switchAccount}
    </>
  );
}

function useLockedAccount(): LockAccount | null {
  const accountId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : null,
  );
  const name = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? (state.loadState.snapshot.account.profile?.displayName ?? null)
      : null,
  );
  return accountId === null ? null : { accountId, name };
}

/** The prompt on the real lock: the backend's status and refusals drive what it says. */
export function LockPrompt({ kind }: { kind: "sealed" | "locked" }) {
  const { locale, messages } = useI18n();
  const text = messages.lock;
  const accountText = messages.accounts;
  const accounts = useAccounts();
  useEffect(() => {
    void loadAccounts();
  }, []);
  const unlock = useSyncExternalStore(
    unlockController.subscribe,
    unlockController.getState,
    unlockController.getState,
  );
  const statusRetryAtMs = useAppLockStore((state) => state.status?.retryAtMs ?? null);
  const account = useLockedAccount();
  const [password, setPassword] = useState("");
  const [capsLock, setCapsLock] = useState(false);
  const [announcement, setAnnouncement] = useState({ text: "", id: 0 });
  const announce = (message: string) =>
    setAnnouncement((current) => ({ text: message, id: current.id + 1 }));
  const input = useRef<HTMLInputElement>(null);
  const wasWaiting = useRef(false);

  // The notice reads the clock each time it renders; the wait's timer renders it again as the
  // countdown's second changes, and when it ends.
  const until = latestRetryAt(unlock.problem?.retryAtMs ?? null, statusRetryAtMs);
  useWaitMs(until);
  const notice = unlockNotice(text, unlock.problem, statusRetryAtMs, Date.now());
  const waiting = (notice?.waitMs ?? 0) > 0;

  // A refusal is said once, with the wait it started; so is a wait that a restart left running,
  // and the wait's end. The ticking countdown itself is not read out.
  const problem = unlock.problem;
  const latest = useRef(notice);
  latest.current = notice;
  useEffect(() => {
    if (problem !== null) announce(latest.current?.text ?? "");
  }, [problem]);
  useEffect(() => {
    if (wasWaiting.current && !waiting) announce(text.waitOver);
    if (!wasWaiting.current && waiting && problem === null) announce(latest.current?.text ?? "");
    wasWaiting.current = waiting;
  }, [waiting, problem, text]);

  // The field takes focus again after a refusal (the button had it).
  useEffect(() => {
    if (problem !== null) input.current?.focus();
  }, [problem]);

  async function submit() {
    const outcome = await unlockController.submit(password, statusRetryAtMs);
    if (outcome === "refused" || outcome === "unlocked") setPassword("");
  }

  // The phone's fingerprint or face (Settings > Lock), offered once per lock and on demand.
  const [biometric, setBiometric] = useState(false);
  const [checking, setChecking] = useState(false);
  const [biometricNote, setBiometricNote] = useState<string | null>(null);
  const fingerprint = async () => {
    if (checking) return;
    setChecking(true);
    try {
      await unlockWithBiometric({ title: text.lockGroup.promptTitle, usePassword: text.lockGroup.promptUsePassword });
    } catch (error) {
      const code = commandErrorCode(error);
      if (code === "biometric_invalidated" || code === "biometric_lockout") {
        setBiometric(false);
        const note = code === "biometric_invalidated" ? text.lockGroup.biometricChanged : text.lockGroup.biometricLockout;
        setBiometricNote(note);
        announce(note);
        input.current?.focus();
      } else if (code !== "biometric_cancelled") input.current?.focus();
    } finally {
      setChecking(false);
    }
  };
  const asked = useRef(false);
  useEffect(() => {
    if (!isMobileRuntime()) return;
    void lockSettingsStatus().then((settings) => {
      setBiometric(settings.biometricOffered);
      if (settings.biometricOffered && !asked.current) { asked.current = true; void fingerprint(); }
    }, () => undefined);
    // Once per mount: a lock screen offers the fingerprint once by itself.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <LockPromptView
      kind={kind}
      account={account}
      password={password}
      onPasswordChange={(value) => {
        setPassword(value);
        setBiometricNote(null);
        unlockController.clearProblem();
      }}
      onSubmit={() => void submit()}
      pending={unlock.pending}
      notice={notice}
      announcement={announcement}
      capsLock={capsLock}
      onCapsLock={setCapsLock}
      inputRef={input}
      clock={<LockClock />}
      ambient={kind === "locked" ? <LockIndicators /> : undefined}
      above={<LockCalls onAnswerRequested={() => input.current?.focus()} />}
      alternative={biometric ? (
        <HubButton type="button" variant="secondary" size="lg" state={Boolean(checking) ? "busy" : "idle"} onClick={() => void fingerprint()}>
          {text.lockGroup.unlockWithBiometric}
        </HubButton>
      ) : null}
      alternativeNote={biometricNote}
      switchAccount={
        <LockAccountSwitch entries={accounts.entries ?? []} text={accountText} locale={locale} />
      }
    />
  );
}
