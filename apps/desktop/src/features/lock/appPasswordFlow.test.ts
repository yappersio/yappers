import { describe, expect, it, vi } from "vitest";

import type { AppLockStatus } from "../../bridge/appLockBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import { createAppPasswordFlow, type AppPasswordFlowDeps } from "./appPasswordFlow";

const text = enCatalog.lock;

function status(overrides: Partial<AppLockStatus> = {}): AppLockStatus {
  return { passwordSet: true, locked: false, keysSealed: false, retryAtMs: null, seq: 1, ...overrides };
}

/**
 * How the shared confirm host behaves, in one place: the question is checked for staleness when it
 * opens, `decide` chooses what the person does, and accepting runs the action while the dialog
 * stays open -- a failure keeps it open with its message, and the person then cancels.
 */
function fakeConfirm(decide: "accept" | "cancel", between: () => void = () => undefined) {
  const requests: ConfirmRequest<unknown>[] = [];
  const failures: string[] = [];
  const confirm = async <R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>> => {
    requests.push(request as ConfirmRequest<unknown>);
    between();
    if (request.target !== undefined && !request.target.isCurrent()) return { status: "invalidated" };
    if (decide === "cancel") return { status: "cancelled" };
    const result = await request.action?.(new AbortController().signal);
    if (result === undefined || result.ok) return { status: "confirmed", value: result?.value };
    failures.push(result.message);
    return { status: "cancelled" };
  };
  return { confirm, requests, failures };
}

function setup(initial: AppLockStatus | null, overrides: Partial<AppPasswordFlowDeps> = {}) {
  let current = initial;
  const confirmation = fakeConfirm("accept");
  const deps: AppPasswordFlowDeps = {
    status: () => current,
    set: vi.fn(async (_current: string | null, _next: string) => status({ seq: 5 })),
    remove: vi.fn(async (_current: string) => status({ passwordSet: false, seq: 6 })),
    applyStatus: vi.fn((next: AppLockStatus) => void (current = next)),
    refreshStatus: vi.fn(),
    confirm: confirmation.confirm,
    text: () => text,
    now: () => 1_000_000,
    armedTriggers: () => [],
    ...overrides,
  };
  return {
    flow: createAppPasswordFlow(deps),
    deps,
    confirmation,
    change(next: AppLockStatus | null) {
      current = next;
    },
  };
}

const NO_PASSWORD = status({ passwordSet: false });

describe("setting an app password", () => {
  it("seals the keys with a new password, twice entered, and hands the status on", async () => {
    const { flow, deps } = setup(NO_PASSWORD);
    expect(await flow.setPassword({ next: "correct horse", repeat: "correct horse" })).toEqual({ kind: "done" });
    expect(deps.set).toHaveBeenCalledWith(null, "correct horse");
    expect(deps.applyStatus).toHaveBeenCalledWith(status({ seq: 5 }));
  });

  it("sends nothing for an empty, over-long or mismatched password", async () => {
    const { flow, deps } = setup(NO_PASSWORD);
    expect(await flow.setPassword({ next: "", repeat: "" })).toEqual({ kind: "invalid", problem: "empty" });
    expect(await flow.setPassword({ next: "x".repeat(1025), repeat: "x".repeat(1025) })).toEqual({
      kind: "invalid",
      problem: "too_long",
    });
    expect(await flow.setPassword({ next: "one password", repeat: "another one" })).toEqual({
      kind: "invalid",
      problem: "mismatch",
    });
    expect(deps.set).not.toHaveBeenCalled();
  });

  it("stops when the state is not the one the form was drawn for: a password is set already, or the app locked", async () => {
    for (const state of [status(), status({ locked: true, seq: 3 }), null]) {
      const { flow, deps } = setup(state);
      expect(await flow.setPassword({ next: "correct horse", repeat: "correct horse" })).toEqual({
        kind: "invalid",
        problem: "stale",
      });
      expect(deps.set).not.toHaveBeenCalled();
    }
  });

  it("tells the backend's refusal and reads the status again when the app locked under it", async () => {
    const { flow, deps } = setup(NO_PASSWORD, {
      set: vi.fn(async () => {
        throw { code: "app_locked" };
      }),
    });
    expect(await flow.setPassword({ next: "correct horse", repeat: "correct horse" })).toEqual({
      kind: "refused",
      refusal: { code: "app_locked", retryAtMs: null },
    });
    expect(deps.refreshStatus).toHaveBeenCalledOnce();
    expect(deps.applyStatus).not.toHaveBeenCalled();
  });

  it("takes one command at a time: a second click while one runs is ignored", async () => {
    let finish: (value: AppLockStatus) => void = () => undefined;
    const { flow, deps } = setup(NO_PASSWORD, {
      set: vi.fn(() => new Promise<AppLockStatus>((resolve) => (finish = resolve))),
    });
    const first = flow.setPassword({ next: "correct horse", repeat: "correct horse" });
    expect(await flow.setPassword({ next: "correct horse", repeat: "correct horse" })).toEqual({ kind: "busy" });
    finish(status({ seq: 5 }));
    expect(await first).toEqual({ kind: "done" });
    expect(deps.set).toHaveBeenCalledOnce();
  });
});

describe("changing the app password", () => {
  const change = { current: "old password", next: "new password", repeat: "new password" };

  it("needs the current password, then the new one twice, and sends both", async () => {
    const { flow, deps } = setup(status());
    expect(await flow.changePassword(change)).toEqual({ kind: "done" });
    expect(deps.set).toHaveBeenCalledWith("old password", "new password");
  });

  it("sends nothing without the current password, or when the new one is the same, or differs", async () => {
    const { flow, deps } = setup(status());
    expect(await flow.changePassword({ ...change, current: "" })).toEqual({
      kind: "invalid",
      problem: "current_required",
    });
    expect(await flow.changePassword({ ...change, next: "old password", repeat: "old password" })).toEqual({
      kind: "invalid",
      problem: "same",
    });
    expect(await flow.changePassword({ ...change, repeat: "typo password" })).toEqual({
      kind: "invalid",
      problem: "mismatch",
    });
    expect(await flow.changePassword({ ...change, next: "", repeat: "" })).toEqual({
      kind: "invalid",
      problem: "empty",
    });
    expect(deps.set).not.toHaveBeenCalled();
  });

  it("tells a wrong current password with the wait the backend named", async () => {
    const { flow } = setup(status(), {
      set: vi.fn(async () => {
        throw { code: "app_password_wrong", retryAtMs: 1_004_000 };
      }),
    });
    expect(await flow.changePassword(change)).toEqual({
      kind: "refused",
      refusal: { code: "app_password_wrong", retryAtMs: 1_004_000 },
    });
  });

  it("stops when there is no password to change, or the app is locked", async () => {
    for (const state of [NO_PASSWORD, status({ locked: true })]) {
      const { flow, deps } = setup(state);
      expect(await flow.changePassword(change)).toEqual({ kind: "invalid", problem: "stale" });
      expect(deps.set).not.toHaveBeenCalled();
    }
  });
});

describe("removing the app password", () => {
  it("asks first through the shared confirm, in danger, and removes once it is accepted", async () => {
    const { flow, deps, confirmation } = setup(status());
    expect(await flow.removePassword({ current: "old password" })).toEqual({ kind: "done" });
    expect(confirmation.requests).toHaveLength(1);
    const question = confirmation.requests[0]!;
    expect(question.tone).toBe("danger");
    expect(question.title).toBe("Remove the app password?");
    expect(question.confirmLabel).toBe("Remove password");
    expect(deps.remove).toHaveBeenCalledWith("old password");
    expect(deps.applyStatus).toHaveBeenCalledWith(status({ passwordSet: false, seq: 6 }));
  });

  it("names the deadhand triggers that go with the password, and only those that are on", async () => {
    const plain = setup(status());
    await plain.flow.removePassword({ current: "old password" });
    expect(plain.confirmation.requests[0]?.details).toBeUndefined();

    const armed = setup(status(), { armedTriggers: () => ["panic", "inactivity"] });
    await armed.flow.removePassword({ current: "old password" });
    expect(armed.confirmation.requests[0]?.details).toBe(
      "It also turns off the panic shortcut and the inactivity wipe, which need the password.",
    );
    const all = setup(status(), { armedTriggers: () => ["panic", "duress", "inactivity"] });
    await all.flow.removePassword({ current: "old password" });
    expect(all.confirmation.requests[0]?.details).toBe(
      "It also turns off the panic shortcut, the duress password and the inactivity wipe, which need the password.",
    );
  });

  it("says when removing the password unlocks this device's locked chats", async () => {
    const { flow, confirmation } = setup(status(), {
      chatLockWarning: () => "Removing the app password unlocks your locked chats.",
    });
    await flow.removePassword({ current: "old password" });
    expect(confirmation.requests[0]?.details).toBe(
      "Removing the app password unlocks your locked chats.",
    );
  });

  it("removes nothing when the question is declined", async () => {
    const declined = fakeConfirm("cancel");
    const { flow, deps } = setup(status(), { confirm: declined.confirm });
    expect(await flow.removePassword({ current: "old password" })).toEqual({ kind: "cancelled" });
    expect(deps.remove).not.toHaveBeenCalled();
  });

  it("does not ask without the current password", async () => {
    const { flow, confirmation } = setup(status());
    expect(await flow.removePassword({ current: "" })).toEqual({
      kind: "invalid",
      problem: "current_required",
    });
    expect(confirmation.requests).toHaveLength(0);
  });

  it("closes the question as stale when the lock lands before it opens, and removes nothing", async () => {
    const holder: { change(next: AppLockStatus | null): void } = { change: () => undefined };
    const queued = fakeConfirm("accept", () => holder.change(status({ locked: true, seq: 2 })));
    const { flow, deps, change } = setup(status(), { confirm: queued.confirm });
    holder.change = change;
    expect(await flow.removePassword({ current: "old password" })).toEqual({
      kind: "invalid",
      problem: "stale",
    });
    expect(deps.remove).not.toHaveBeenCalled();
  });

  it("does not remove when the state changed after the question opened but before it was accepted", async () => {
    let current: AppLockStatus = status();
    const deps: AppPasswordFlowDeps = {
      status: () => current,
      set: vi.fn(),
      remove: vi.fn(async () => status({ passwordSet: false })),
      applyStatus: vi.fn(),
      refreshStatus: vi.fn(),
      confirm: async <R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>> => {
        // The question is current when it opens; the lock lands before the person accepts.
        expect(request.target?.isCurrent()).toBe(true);
        current = status({ locked: true, seq: 2 });
        const result = await request.action?.(new AbortController().signal);
        expect(result).toEqual({ ok: false, message: text.settings.removeChanged });
        return { status: "cancelled" };
      },
      text: () => text,
      now: () => 0,
      armedTriggers: () => [],
    };
    const flow = createAppPasswordFlow(deps);
    expect(await flow.removePassword({ current: "old password" })).toEqual({ kind: "cancelled" });
    expect(deps.remove).not.toHaveBeenCalled();
  });

  it("keeps the dialog open with the refusal and its wait, and names the refusal when it is left", async () => {
    const { flow, confirmation } = setup(status(), {
      remove: vi.fn(async () => {
        throw { code: "app_password_wrong", retryAtMs: 1_012_000 };
      }),
    });
    expect(await flow.removePassword({ current: "wrong one" })).toEqual({
      kind: "refused",
      refusal: { code: "app_password_wrong", retryAtMs: 1_012_000 },
    });
    expect(confirmation.failures).toEqual(["That password is not right. Try again in 12 seconds."]);
  });

  it("stops when there is no password to remove", async () => {
    const { flow, confirmation } = setup(NO_PASSWORD);
    expect(await flow.removePassword({ current: "old password" })).toEqual({
      kind: "invalid",
      problem: "stale",
    });
    expect(confirmation.requests).toHaveLength(0);
  });

  it("takes no second command while the question is open", async () => {
    let answer: (result: ConfirmResult<unknown>) => void = () => undefined;
    const { flow } = setup(status(), {
      confirm: () => new Promise((resolve) => (answer = resolve as typeof answer)),
    });
    const first = flow.removePassword({ current: "old password" });
    expect(await flow.removePassword({ current: "old password" })).toEqual({ kind: "busy" });
    expect(await flow.changePassword({ current: "a", next: "b", repeat: "b" })).toEqual({ kind: "busy" });
    answer({ status: "cancelled" });
    expect(await first).toEqual({ kind: "cancelled" });
  });
});
