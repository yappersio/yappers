import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  ACCOUNTS_PHASE_EVENT,
  accountsAdd,
  accountsAvatar,
  accountsBindUi,
  accountsList,
  accountsRemove,
  accountsRename,
  accountsSwitch,
  listenForAccountsPhase,
  parseAccountAvatar,
  parseAccountBinding,
  parseAccountSlotEntry,
  parseAccountSlots,
} from "./accountsBridge";
import { BridgeValidationError } from "./commandErrors";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const SLOT_A = "0123456789abcdef";
const SLOT_B = "fedcba9876543210";
const ACCOUNT = "a".repeat(64);
const BAD_SLOTS: unknown[] = ["0123456789abcde", "0123456789ABCDEF", "0123456789abcdef0", "../../x", "", 12, null];

function entry(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    slot: SLOT_A,
    label: "Work",
    displayName: "Deniz",
    accountId: ACCOUNT,
    hasAvatar: false,
    active: true,
    state: "ready",
    lastFailure: null,
    lastActiveAtMs: 1_784_900_900_000,
    pushWaiting: false,
    ...overrides,
  };
}

function without(field: string): Record<string, unknown> {
  const row = entry();
  delete row[field];
  return row;
}

const two = {
  accounts: [entry(), entry({ slot: SLOT_B, active: false, accountId: null, state: "setup", label: "" })],
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

describe("an account slot row", () => {
  it("reads every field of a ready, a setup and an attention row", () => {
    expect(parseAccountSlotEntry(entry())).toEqual(entry());
    const setup = entry({ state: "setup", accountId: null, displayName: null, lastActiveAtMs: null });
    expect(parseAccountSlotEntry(setup)).toEqual(setup);
    expect(parseAccountSlotEntry(entry({ state: "attention", lastFailure: "store_corrupt", pushWaiting: true })))
      .toMatchObject({ state: "attention", lastFailure: "store_corrupt", pushWaiting: true });
  });

  it.each(BAD_SLOTS)("refuses the slot %j", (slot) => {
    expect(() => parseAccountSlotEntry(entry({ slot }))).toThrow(BridgeValidationError);
  });

  it.each([
    ["a missing field", without("pushWaiting")],
    ["an unknown field", entry({ unread: 3 })],
    ["an unknown state", entry({ state: "draining" })],
    ["a setup row with an account", entry({ state: "setup" })],
    ["a label over 32 characters", entry({ label: "x".repeat(33) })],
    ["a label with a control character", entry({ label: "Work\n" })],
    ["an account id that is not 64 hex", entry({ accountId: "abc" })],
    ["a failure that is not a code", entry({ lastFailure: "Store failed!" })],
    ["a negative time", entry({ lastActiveAtMs: -1 })],
    ["a flag that is not a boolean", entry({ active: "yes" })],
    ["a display name that is not text", entry({ displayName: 7 })],
  ])("refuses %s", (_name, row) => {
    expect(() => parseAccountSlotEntry(row)).toThrow(BridgeValidationError);
  });

  it("keeps a 32-character label as typed", () => {
    const label = `${"İş hesabı ".repeat(3)}ab`;
    expect([...label]).toHaveLength(32);
    expect(parseAccountSlotEntry(entry({ label })).label).toBe(label);
  });
});

describe("the account list", () => {
  it("reads distinct slots with one open account, or none when the root failed to open", () => {
    expect(parseAccountSlots(two).map((row) => row.slot)).toEqual([SLOT_A, SLOT_B]);
    expect(parseAccountSlots({ accounts: [entry({ active: false })] })).toHaveLength(1);
  });

  it("refuses a repeated slot, two open accounts or an unknown field", () => {
    expect(() => parseAccountSlots({ accounts: [entry(), entry({ active: false })] })).toThrow(BridgeValidationError);
    expect(() => parseAccountSlots({ accounts: [entry(), entry({ slot: SLOT_B })] })).toThrow(BridgeValidationError);
    expect(() => parseAccountSlots({ accounts: [entry()], extra: true })).toThrow(BridgeValidationError);
  });
});

describe("the page's bind", () => {
  it("reads the slot and the session, a failed slot's session 0 included", () => {
    expect(parseAccountBinding({ slot: SLOT_A, sessionId: "42" })).toEqual({ slot: SLOT_A, sessionId: "42" });
    expect(parseAccountBinding({ slot: SLOT_A, sessionId: "0" }).sessionId).toBe("0");
  });

  it("reads a root-scope failure's empty slot, and only with session 0", () => {
    expect(parseAccountBinding({ slot: "", sessionId: "0" })).toEqual({ slot: "", sessionId: "0" });
    expect(() => parseAccountBinding({ slot: "", sessionId: "1" })).toThrow(BridgeValidationError);
  });

  it.each(BAD_SLOTS.filter((slot) => slot !== ""))("refuses the slot %j", (slot) => {
    expect(() => parseAccountBinding({ slot, sessionId: "1" })).toThrow(BridgeValidationError);
  });

  it.each([1, "", "01", "-1", "1.5", "123456789012345678901"])("refuses the session %j", (sessionId) => {
    expect(() => parseAccountBinding({ slot: SLOT_A, sessionId })).toThrow(BridgeValidationError);
  });
});

describe("the switcher avatar", () => {
  it("reads bytes, and none for null or empty", () => {
    const bytes = new Uint8Array([1, 2, 3]).buffer;
    expect(parseAccountAvatar(bytes)).toBe(bytes);
    expect(parseAccountAvatar(null)).toBeNull();
    expect(parseAccountAvatar(new ArrayBuffer(0))).toBeNull();
  });

  it("refuses anything else and an oversized image", () => {
    expect(() => parseAccountAvatar([1, 2, 3])).toThrow(BridgeValidationError);
    expect(() => parseAccountAvatar(new ArrayBuffer(1024 * 1024 + 1))).toThrow(BridgeValidationError);
  });
});

describe("the account commands", () => {
  it("send their arguments and read their answers", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ slot: SLOT_A, sessionId: "7" });
    await expect(accountsBindUi()).resolves.toEqual({ slot: SLOT_A, sessionId: "7" });
    expect(invoke).toHaveBeenLastCalledWith("accounts_bind_ui");

    vi.mocked(invoke).mockResolvedValueOnce(two);
    await expect(accountsList()).resolves.toHaveLength(2);
    expect(invoke).toHaveBeenLastCalledWith("accounts_list");

    vi.mocked(invoke).mockResolvedValueOnce(null);
    await expect(accountsAdd()).resolves.toBeUndefined();
    expect(invoke).toHaveBeenLastCalledWith("accounts_add");

    vi.mocked(invoke).mockResolvedValueOnce(null);
    await accountsSwitch(SLOT_B);
    expect(invoke).toHaveBeenLastCalledWith("accounts_switch", { slot: SLOT_B, force: false });
    vi.mocked(invoke).mockResolvedValueOnce(null);
    await accountsSwitch(SLOT_B, true);
    expect(invoke).toHaveBeenLastCalledWith("accounts_switch", { slot: SLOT_B, force: true });

    vi.mocked(invoke).mockResolvedValueOnce(two);
    await expect(accountsRename(SLOT_B, "Home")).resolves.toHaveLength(2);
    expect(invoke).toHaveBeenLastCalledWith("accounts_rename", { slot: SLOT_B, label: "Home" });

    vi.mocked(invoke).mockResolvedValueOnce({ accounts: [entry()] });
    await expect(accountsRemove(SLOT_B)).resolves.toHaveLength(1);
    expect(invoke).toHaveBeenLastCalledWith("accounts_remove", { slot: SLOT_B, force: false });
    vi.mocked(invoke).mockResolvedValueOnce(null);
    await expect(accountsRemove(SLOT_A, true)).resolves.toBeNull();
    expect(invoke).toHaveBeenLastCalledWith("accounts_remove", { slot: SLOT_A, force: true });

    vi.mocked(invoke).mockResolvedValueOnce(null);
    await expect(accountsAvatar(SLOT_A)).resolves.toBeNull();
    expect(invoke).toHaveBeenLastCalledWith("accounts_avatar", { slot: SLOT_A });
  });

  it("never sends a slot that is not one", async () => {
    for (const slot of ["../x", "0123456789ABCDEF", "0123456789abcde"]) {
      await expect(accountsSwitch(slot)).rejects.toThrow(BridgeValidationError);
      await expect(accountsRename(slot, "x")).rejects.toThrow(BridgeValidationError);
      await expect(accountsRemove(slot)).rejects.toThrow(BridgeValidationError);
      await expect(accountsAvatar(slot)).rejects.toThrow(BridgeValidationError);
    }
    expect(invoke).not.toHaveBeenCalled();
  });

  it("refuses an answer where none is expected, and a bind the host shaped wrongly", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ slot: SLOT_A });
    await expect(accountsSwitch(SLOT_A)).rejects.toThrow(BridgeValidationError);
    vi.mocked(invoke).mockResolvedValueOnce({ slot: "../x", sessionId: "1" });
    await expect(accountsBindUi()).rejects.toThrow(BridgeValidationError);
  });
});

describe("the accounts-phase event", () => {
  it("hands on a switch and ignores anything else", async () => {
    vi.mocked(listen).mockResolvedValue(() => undefined);
    const phases: string[] = [];
    await listenForAccountsPhase((phase) => phases.push(phase));
    const [event, handler] = vi.mocked(listen).mock.calls[0]!;
    expect(event).toBe(ACCOUNTS_PHASE_EVENT);
    for (const payload of ["switching", "ready", null, { phase: "switching" }]) {
      (handler as (event: { payload: unknown }) => void)({ payload });
    }
    expect(phases).toEqual(["switching"]);
  });
});
