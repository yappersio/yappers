export interface RecoveryRevealCopy {
  showWordsWrongPassword: string;
  showWordsUnavailable: string;
  showWordsFailed: string;
  showWordsWait: string;
}

export function recoveryRevealError(code: string, text: RecoveryRevealCopy): string {
  switch (code) {
    case "app_password_wrong": return text.showWordsWrongPassword;
    case "app_password_throttled": return text.showWordsWait;
    case "not_admin_device":
    case "root_unavailable": return text.showWordsUnavailable;
    default: return text.showWordsFailed;
  }
}

/** What a reveal needs from the screen it runs on. */
export interface RecoveryRevealSteps {
  /** An app password is set: the in-app confirmation asks for it. */
  passwordSet: boolean;
  /** The in-app confirmation with its password field; `action` runs on Confirm until `signal` aborts. */
  askPassword(
    action: (signal: AbortSignal, password: string | undefined) => Promise<{ ok: true } | { ok: false; message: string }>,
  ): Promise<unknown>;
  /** The host's reveal: with no password it asks the person itself (a native dialog, or the platform's prompt). */
  reveal(password: string | undefined): Promise<string[]>;
  show(words: string[]): void;
  fail(message: string): void;
  errorCode(error: unknown): string;
  text: RecoveryRevealCopy;
}

/**
 * Show recovery words. With an app password the in-app confirmation asks for it. Without one the
 * host's own prompt is the only confirmation (M1: no webview input counts as one): an in-app
 * confirmation in front of it stayed open and locked, Escape included, while the native dialog
 * waited behind it. A declined host prompt says nothing; any other failure says why.
 */
export async function revealRecoveryWordsSteps(steps: RecoveryRevealSteps): Promise<void> {
  if (steps.passwordSet) {
    await steps.askPassword(async (signal, password) => {
      try {
        const words = await steps.reveal(password);
        if (!signal.aborted) steps.show(words);
        return { ok: true };
      } catch (error) {
        return { ok: false, message: recoveryRevealError(steps.errorCode(error), steps.text) };
      }
    });
    return;
  }
  try {
    steps.show(await steps.reveal(undefined));
  } catch (error) {
    const code = steps.errorCode(error);
    if (code !== "recovery_confirmation_required") steps.fail(recoveryRevealError(code, steps.text));
  }
}
