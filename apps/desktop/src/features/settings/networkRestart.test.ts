import { describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import { applyBehindRestartWarning, singleFlight, type RestartGuard } from "./networkRestart";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const TEXT = enCatalog.network;

type Decision = "accept" | "decline" | "invalidate";

/**
 * A guard on fakes. `accept` runs the request's action a moment after it was asked, as the
 * confirm host does once the person accepts: an action that fails closes the dialog as
 * invalidated when its target went stale, else keeps a message in `failures` (the host shows it
 * in the dialog, which stays open until the person cancels).
 */
function guardOf(options: { running?: boolean; inCall?: boolean; decision?: Decision } = {}) {
  const asked: ConfirmRequest<unknown>[] = [];
  const failures: string[] = [];
  const guard: RestartGuard = {
    running: () => options.running ?? true,
    inCall: () => options.inCall ?? false,
    text: TEXT,
    confirm: async <R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>> => {
      asked.push(request as ConfirmRequest<unknown>);
      switch (options.decision ?? "accept") {
        case "decline":
          return { status: "cancelled" };
        case "invalidate":
          return { status: "invalidated" };
        case "accept": {
          await Promise.resolve();
          const outcome = await request.action?.(new AbortController().signal);
          if (outcome === undefined) return { status: "confirmed" };
          if (outcome.ok) return { status: "confirmed", value: outcome.value };
          if (request.target?.isCurrent() === false) return { status: "invalidated" };
          failures.push(outcome.message);
          return { status: "cancelled" };
        }
      }
    },
  };
  return { guard, asked, failures };
}

describe("applyBehindRestartWarning", () => {
  it("applies at once while the network does not run, and asks nothing", async () => {
    const { guard, asked } = guardOf({ running: false });
    const apply = vi.fn().mockResolvedValue("applied");
    await expect(applyBehindRestartWarning(guard, true, () => true, apply)).resolves.toEqual({
      status: "done",
      value: "applied",
    });
    expect(apply).toHaveBeenCalledTimes(1);
    expect(asked).toHaveLength(0);
  });

  it("applies at once when the change restarts nothing, and asks nothing", async () => {
    const { guard, asked } = guardOf();
    const apply = vi.fn().mockResolvedValue("applied");
    await expect(applyBehindRestartWarning(guard, false, () => true, apply)).resolves.toEqual({
      status: "done",
      value: "applied",
    });
    expect(apply).toHaveBeenCalledTimes(1);
    expect(asked).toHaveLength(0);
  });

  it("asks first while the network runs, and applies once the person accepts", async () => {
    const { guard, asked } = guardOf();
    const apply = vi.fn().mockResolvedValue("applied");
    await expect(applyBehindRestartWarning(guard, true, () => true, apply)).resolves.toEqual({
      status: "done",
      value: "applied",
    });
    expect(asked).toHaveLength(1);
    expect(asked[0]).toMatchObject({
      title: TEXT.restartTitle,
      description: TEXT.restartDescription,
      confirmLabel: TEXT.restartConfirm,
      tone: "neutral",
    });
    expect(TEXT.restartDescription).toContain("Calls and file transfers");
    expect(apply).toHaveBeenCalledTimes(1);
  });

  it("names a call in progress", async () => {
    const { guard, asked } = guardOf({ inCall: true });
    await applyBehindRestartWarning(guard, true, () => true, vi.fn().mockResolvedValue(null));
    expect(asked[0]?.description).toBe(TEXT.restartInCallDescription);
    expect(TEXT.restartInCallDescription).toContain("Your call and file transfers");
  });

  it("applies nothing when the person declines", async () => {
    const { guard } = guardOf({ decision: "decline" });
    const apply = vi.fn();
    await expect(applyBehindRestartWarning(guard, true, () => true, apply)).resolves.toEqual({
      status: "declined",
    });
    expect(apply).not.toHaveBeenCalled();
  });

  it("applies nothing when the page moved on while the person decided", async () => {
    let shown = true;
    const { guard, asked, failures } = guardOf();
    const apply = vi.fn();
    const pending = applyBehindRestartWarning(guard, true, () => shown, apply);
    shown = false;
    await expect(pending).resolves.toEqual({ status: "stale" });
    expect(apply).not.toHaveBeenCalled();
    expect(failures).toEqual([]);
    // The host closes the dialog with this message once the target is stale.
    expect(asked[0]?.target?.isCurrent()).toBe(false);
    expect(asked[0]?.target?.invalidatedMessage).toBe(TEXT.restartStale);
  });

  it("reports a dialog the host closed as stale", async () => {
    const { guard } = guardOf({ decision: "invalidate" });
    const apply = vi.fn();
    await expect(applyBehindRestartWarning(guard, true, () => true, apply)).resolves.toEqual({
      status: "stale",
    });
    expect(apply).not.toHaveBeenCalled();
  });
});

describe("singleFlight", () => {
  it("ignores a second click while the first is under way, then runs the next", async () => {
    const once = singleFlight();
    let finish: (value: string) => void = () => {};
    const first = vi.fn(
      () =>
        new Promise<string>((resolve) => {
          finish = resolve;
        }),
    );
    const second = vi.fn().mockResolvedValue("second");

    const pending = once(first);
    await expect(once(second)).resolves.toBeUndefined();
    expect(second).not.toHaveBeenCalled();

    finish("first");
    await expect(pending).resolves.toBe("first");
    await expect(once(second)).resolves.toBe("second");
    expect(first).toHaveBeenCalledTimes(1);
    expect(second).toHaveBeenCalledTimes(1);
  });

  it("frees the slot when the task fails", async () => {
    const once = singleFlight();
    await expect(once(() => Promise.reject(new Error("no backend")))).rejects.toThrow("no backend");
    await expect(once(() => Promise.resolve("again"))).resolves.toBe("again");
  });
});
