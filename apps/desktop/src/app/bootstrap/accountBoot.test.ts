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
    whileInactive: "light",
    inactiveEligible: true,
    passwordSealed: false,
  };
}

function slotKey(binding: AccountBinding): string {
  return binding.storageEpoch === 0 ? binding.slot : `${binding.slot}:${binding.storageEpoch}`;
}

function harness(options: {
  binding?: AccountBinding;
  entries?: AccountSlotEntry[];
  mirror?: string | null;
  guard?: boolean;
  pending?: string[];
  failPurges?: number;
} = {}) {
  const order: string[] = [];
  let mirror = options.mirror ?? SLOT_A;
  let guard = options.guard ?? false;
  let reloads = 0;
  let purges = 0;
  const deps: AccountBootDependencies = {
    async purgePending() {
      order.push("purge-pending");
      return options.pending ?? [];
    },
    async purgeStorage(slots) {
      order.push(`purge:${slots.join(",")}`);
      purges += 1;
      if (purges <= (options.failPurges ?? 0)) throw new Error("storage refused");
    },
    async acknowledgePurge(slots) {
      order.push(`ack:${slots.join(",")}`);
    },
    async bind() {
      order.push("bind");
      return options.binding ?? { slot: SLOT_A, sessionId: "1", storageEpoch: 0 };
    },
    async list() {
      order.push("list");
      return options.entries ?? [entry(SLOT_A), entry(SLOT_B)];
    },
    mirrorMatches: (binding) => mirror === slotKey(binding),
    writeMirror: (binding) => { mirror = slotKey(binding); },
    async sweep(slots) {
      order.push(`sweep:${slots.join(",")}`);
    },
    reload: () => { reloads += 1; order.push("reload"); },
    reloadGuardUsed: () => guard,
    useReloadGuard: () => { guard = true; },
    clearReloadGuard: () => { guard = false; },
  };
  return { deps, order, reloads: () => reloads, guard: () => guard, purges: () => purges };
}

describe("the account boot", () => {
  it("purges before the bind, then lists and sweeps the listed slots", async () => {
    const test = harness();
    await expect(runAccountBoot(test.deps)).resolves.toEqual({
      binding: { slot: SLOT_A, sessionId: "1", storageEpoch: 0 },
      reloaded: false,
    });
    expect(test.order).toEqual(["purge-pending", "bind", "list", `sweep:${SLOT_A},${SLOT_B}`]);
  });

  it("corrects a different mirror and reloads once, without listing or sweeping", async () => {
    const test = harness({ binding: { slot: SLOT_B, sessionId: "2", storageEpoch: 0 }, mirror: SLOT_A });
    await expect(runAccountBoot(test.deps)).resolves.toMatchObject({ reloaded: true });
    expect(test.reloads()).toBe(1);
    expect(test.guard()).toBe(true);
    expect(test.order).toEqual(["purge-pending", "bind", "reload"]);
  });

  it("does not reload twice while the one-shot guard stands", async () => {
    const test = harness({ binding: { slot: SLOT_B, sessionId: "2", storageEpoch: 0 }, mirror: SLOT_A, guard: true });
    await expect(runAccountBoot(test.deps)).resolves.toMatchObject({ reloaded: false });
    expect(test.reloads()).toBe(0);
    // The guard stays: a mirror that will not stick must not start a reload loop.
    expect(test.order).toEqual([
      "purge-pending",
      "bind",
      "list",
      `sweep:${SLOT_A},${SLOT_B}`,
    ]);
  });

  it("clears the one-shot guard once the mirror agrees", async () => {
    const test = harness({ guard: true, mirror: SLOT_A });
    await runAccountBoot(test.deps);
    expect(test.guard()).toBe(false);
  });

  it("lists and sweeps the slots when no account is open, without reloading", async () => {
    const test = harness({ binding: { slot: "", sessionId: "0", storageEpoch: 0 } });
    await expect(runAccountBoot(test.deps)).resolves.toEqual({
      binding: { slot: "", sessionId: "0", storageEpoch: 0 },
      reloaded: false,
    });
    expect(test.order).toEqual(["purge-pending", "bind", "list", `sweep:${SLOT_A},${SLOT_B}`]);
  });

  it("purges a pending slot before the bind and acknowledges only after it", async () => {
    const test = harness({ pending: [SLOT_B] });
    await runAccountBoot(test.deps);
    expect(test.order).toEqual([
      "purge-pending",
      `purge:${SLOT_B}`,
      `ack:${SLOT_B}`,
      "bind",
      "list",
      `sweep:${SLOT_A},${SLOT_B}`,
    ]);
  });

  it("purges before the picker's list too", async () => {
    const test = harness({ binding: { slot: "", sessionId: "0", storageEpoch: 0 }, pending: [SLOT_A] });
    await runAccountBoot(test.deps);
    expect(test.order).toEqual([
      "purge-pending",
      `purge:${SLOT_A}`,
      `ack:${SLOT_A}`,
      "bind",
      "list",
      `sweep:${SLOT_A},${SLOT_B}`,
    ]);
  });

  it("does not acknowledge a failed purge, still binds, and retries it at the next boot", async () => {
    const test = harness({ pending: [SLOT_B], failPurges: 1 });
    await runAccountBoot(test.deps);
    expect(test.order).toEqual([
      "purge-pending",
      `purge:${SLOT_B}`,
      "bind",
      "list",
      `sweep:${SLOT_A},${SLOT_B}`,
    ]);
    expect(test.purges()).toBe(1);

    await runAccountBoot(test.deps);
    expect(test.order.slice(5)).toEqual([
      "purge-pending",
      `purge:${SLOT_B}`,
      `ack:${SLOT_B}`,
      "bind",
      "list",
      `sweep:${SLOT_A},${SLOT_B}`,
    ]);
  });

  it("binds without acknowledging when the purge never settles (D03)", async () => {
    const test = harness({ pending: [SLOT_B] });
    test.deps.purgeStorage = () => new Promise<void>(() => undefined);
    await runAccountBoot(test.deps, 5);
    expect(test.order).toEqual(["purge-pending", "bind", "list", `sweep:${SLOT_A},${SLOT_B}`]);
  });
});
