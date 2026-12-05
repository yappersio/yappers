// SD-14: data Start fresh kept aside for a slot is never removed without a confirm that names it.

import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../bridge/accountsBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/accountsBridge")>()),
  accountsRemove: vi.fn(),
  accountsSwitch: vi.fn(),
}));

import { accountsRemove, accountsSwitch, type AccountSlotEntry } from "../../bridge/accountsBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import type { Confirm } from "../../shared/ui/overlay/useConfirm";
import { leaveAddedAccount, removeAccount } from "./accountActions";

const OLD_DATA = { code: "account_remove_has_old_data" };

function entry(): AccountSlotEntry {
  return {
    slot: "0123456789abcdef",
    label: "Fresh",
    displayName: null,
    accountId: null,
    hasAvatar: false,
    active: true,
    state: "ready",
    lastFailure: null,
    lastActiveAtMs: null,
    pushWaiting: false,
    autoOpen: false,
    unreadCount: 0,
    whileInactive: "light",
    inactiveEligible: true,
    passwordSealed: false,
  } as AccountSlotEntry;
}

describe("old data kept aside by Start fresh", () => {
  beforeEach(() => {
    vi.mocked(accountsRemove).mockReset();
    vi.mocked(accountsSwitch).mockReset();
  });

  it("Back to {account} only switches back and keeps the slot with its old data", async () => {
    vi.mocked(accountsRemove).mockRejectedValueOnce(OLD_DATA);
    vi.mocked(accountsSwitch).mockResolvedValueOnce(undefined);
    await leaveAddedAccount("0123456789abcdef", "fedcba9876543210", "Work", "en");
    expect(accountsRemove).toHaveBeenCalledTimes(1);
    expect(accountsRemove).toHaveBeenCalledWith("0123456789abcdef");
    expect(accountsSwitch).toHaveBeenCalledWith("fedcba9876543210", false);
  });

  it("Remove asks again for the old data and stops when that is declined", async () => {
    vi.mocked(accountsRemove).mockRejectedValueOnce(OLD_DATA);
    const confirm = vi.fn()
      .mockResolvedValueOnce({ status: "confirmed" })
      .mockResolvedValueOnce({ status: "cancelled" });
    const removed = await removeAccount(entry(), confirm as unknown as Confirm, enCatalog.accounts, "en");
    expect(removed).toBe(false);
    expect(accountsRemove).toHaveBeenCalledTimes(1);
    expect(confirm.mock.calls[1]?.[0].title).toBe(enCatalog.accounts.remove.oldData.title("Fresh"));
  });

  it("Remove deletes the old data only after that second confirm", async () => {
    vi.mocked(accountsRemove).mockRejectedValueOnce(OLD_DATA).mockResolvedValueOnce(null);
    const confirm = vi.fn().mockResolvedValue({ status: "confirmed" });
    const removed = await removeAccount(entry(), confirm as unknown as Confirm, enCatalog.accounts, "en");
    expect(removed).toBe(true);
    expect(accountsRemove).toHaveBeenLastCalledWith("0123456789abcdef", false, true);
  });
});
