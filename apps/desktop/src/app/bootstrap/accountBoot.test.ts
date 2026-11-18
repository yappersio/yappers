import { describe, expect, it } from "vitest";

import type { AccountBinding, AccountSlotEntry } from "../../bridge/accountsBridge";
import { runAccountBoot, type AccountBootDependencies } from "./accountBoot";

const SLOT_A = "0123456789abcdef";
const SLOT_B = "fedcba9876543210";

function entry(slot: string): AccountSlotEntry {
  return {
    slot,
    label: "",
    displayName: null,
    accountId: null,
    hasAvatar: false,
    active: slot === SLOT_A,
    state: "setup",
    lastFailure: null,
    lastActiveAtMs: null,
    pushWaiting: false,
    autoOpen: false,
    unreadCount: 0,
  };
}

function harness(options: {
  binding?: AccountBinding;
  entries?: AccountSlotEntry[];
  mirror?: string | null;
  guard?: boolean;
} = {}) {
  const order: string[] = [];
  let mirror = options.mirror ?? SLOT_A;
  let guard = options.guard ?? false;
  let reloads = 0;
  const deps: AccountBootDependencies = {
    async bind() {
      order.push("bind");
      return options.binding ?? { slot: SLOT_A, sessionId: "1" };
    },
    async list() {
      order.push("list");
      return options.entries ?? [entry(SLOT_A), entry(SLOT_B)];
    },
    mirrorMatches: (slot) => mirror === slot,
    writeMirror: (slot) => { mirror = slot; },
    async sweep(slots) {
      order.push(`sweep:${slots.join(",")}`);
    },
    reload: () => { reloads += 1; order.push("reload"); },
    reloadGuardUsed: () => guard,
    useReloadGuard: () => { guard = true; },
    clearReloadGuard: () => { guard = false; },
  };
  return { deps, order, reloads: () => reloads, guard: () => guard };
}

describe("the account boot", () => {
  it("binds first, then lists and sweeps the listed slots", async () => {
    const test = harness();
    await expect(runAccountBoot(test.deps)).resolves.toEqual({
      binding: { slot: SLOT_A, sessionId: "1" },
      reloaded: false,
    });
    expect(test.order).toEqual(["bind", "list", `sweep:${SLOT_A},${SLOT_B}`]);
  });

  it("corrects a different mirror and reloads once, without listing or sweeping", async () => {
    const test = harness({ binding: { slot: SLOT_B, sessionId: "2" }, mirror: SLOT_A });
    await expect(runAccountBoot(test.deps)).resolves.toMatchObject({ reloaded: true });
    expect(test.reloads()).toBe(1);
    expect(test.guard()).toBe(true);
    expect(test.order).toEqual(["bind", "reload"]);
  });

  it("does not reload twice while the one-shot guard stands", async () => {
    const test = harness({ binding: { slot: SLOT_B, sessionId: "2" }, mirror: SLOT_A, guard: true });
    await expect(runAccountBoot(test.deps)).resolves.toMatchObject({ reloaded: false });
    expect(test.reloads()).toBe(0);
    // The guard stays: a mirror that will not stick must not start a reload loop.
    expect(test.order).toEqual(["bind", "list", `sweep:${SLOT_A},${SLOT_B}`]);
  });

  it("clears the one-shot guard once the mirror agrees", async () => {
    const test = harness({ guard: true, mirror: SLOT_A });
    await runAccountBoot(test.deps);
    expect(test.guard()).toBe(false);
  });

  it("lists and sweeps the slots when no account is open, without reloading", async () => {
    const test = harness({ binding: { slot: "", sessionId: "0" } });
    await expect(runAccountBoot(test.deps)).resolves.toEqual({
      binding: { slot: "", sessionId: "0" },
      reloaded: false,
    });
    expect(test.order).toEqual(["bind", "list", `sweep:${SLOT_A},${SLOT_B}`]);
  });
});
