// What onboarding's password step does with what was typed (test round 1, T30): the two entries
// decide whether anything is sent, and a failure of the create or import call is told in the
// words of the app password when it is one of its codes. Pure, so every case is a table the tests
// walk.

import { passwordProblem } from "../../lock/lockModel";

export type PasswordStepDecision =
  /** Continue with this password: the account is created or imported with its keys sealed by it. */
  | { kind: "send"; password: string }
  /** Nothing is sent; the person is told why. */
  | { kind: "problem"; problem: "empty" | "too_long" | "mismatch" };

/**
 * The step's primary button: the password and its repeat must be a password the backend takes
 * (not empty, at most 1,024 bytes) and be the same twice. Skipping is not decided here: it sends
 * no password at all.
 */
export function decidePasswordStep(password: string, repeat: string): PasswordStepDecision {
  const problem = passwordProblem(password);
  if (problem !== null) return { kind: "problem", problem };
  return password === repeat ? { kind: "send", password } : { kind: "problem", problem: "mismatch" };
}

/** What a failure says: the app password's own codes in the lock's words, the rest in onboarding's. */
export function passwordStepError(
  lock: { refusal(code: string): string },
  onboarding: { error(code: string): string },
  code: string,
): string {
  return code.startsWith("app_password_") ? lock.refusal(code) : onboarding.error(code);
}
