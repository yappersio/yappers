import { describe, expect, it, vi } from "vitest";
import { recoveryRevealError, revealRecoveryWordsSteps, type RecoveryRevealSteps } from "./recoveryRevealError";
import { recoveryMessages as en } from "../../i18n/catalogs/en/recovery";
import { recoveryMessages as tr } from "../../i18n/catalogs/tr/recovery";

describe("recovery reveal errors", () => {
  for (const text of [en, tr]) {
    it("maps password, availability, and unexpected errors to localized copy", () => {
      expect(recoveryRevealError("app_password_wrong", text)).toBe(text.showWordsWrongPassword);
      expect(recoveryRevealError("app_password_throttled", text)).toBe(text.showWordsWait);
      expect(recoveryRevealError("not_admin_device", text)).toBe(text.showWordsUnavailable);
      expect(recoveryRevealError("root_unavailable", text)).toBe(text.showWordsUnavailable);
      expect(recoveryRevealError("unexpected", text)).toBe(text.showWordsFailed);
    });
  }
});

describe("showing recovery words", () => {
  function steps(overrides: Partial<RecoveryRevealSteps>): RecoveryRevealSteps & { shown: string[][]; failed: string[] } {
    const shown: string[][] = [];
    const failed: string[] = [];
    return {
      passwordSet: false,
      askPassword: vi.fn(async () => undefined),
      reveal: vi.fn(async () => ["alpha", "beta"]),
      show: (words) => shown.push(words),
      fail: (message) => failed.push(message),
      errorCode: (error) => (error as { code: string }).code,
      text: en,
      shown,
      failed,
      ...overrides,
    };
  }

  it("without an app password asks nothing in the app: the host's own prompt confirms", async () => {
    const run = steps({});
    await revealRecoveryWordsSteps(run);
    expect(run.askPassword).not.toHaveBeenCalled();
    expect(run.reveal).toHaveBeenCalledWith(undefined);
    expect(run.shown).toEqual([["alpha", "beta"]]);
  });

  it("without an app password says nothing when the host prompt is declined, and why for anything else", async () => {
    const declined = steps({ reveal: vi.fn(async () => { throw { code: "recovery_confirmation_required" }; }) });
    await revealRecoveryWordsSteps(declined);
    expect(declined.failed).toEqual([]);
    const broken = steps({ reveal: vi.fn(async () => { throw { code: "root_unavailable" }; }) });
    await revealRecoveryWordsSteps(broken);
    expect(broken.failed).toEqual([en.showWordsUnavailable]);
  });

  it("with an app password reveals through the in-app confirmation's password", async () => {
    let answer: unknown = null;
    const run = steps({
      passwordSet: true,
      askPassword: vi.fn(async (action) => { answer = await action(new AbortController().signal, "secret"); }),
    });
    await revealRecoveryWordsSteps(run);
    expect(run.reveal).toHaveBeenCalledWith("secret");
    expect(answer).toEqual({ ok: true });
    expect(run.shown).toEqual([["alpha", "beta"]]);
  });
});
