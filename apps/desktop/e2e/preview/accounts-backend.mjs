// The account commands the page's bind, the switcher, Settings › Accounts
// and the removal flow call (#156), over the preview world's rows. Mutations
// change the list the next call reads.

const LABEL_MAX_CHARS = 32;
const CONTROL_CHARACTER = /\p{Cc}/u;

function list(world) {
  return { accounts: world.accounts };
}

export function accountsHandlers(world) {
  const find = (slot) => world.accounts.find((entry) => entry.slot === slot);
  return {
    accounts_bind_ui() {
      const active = world.accounts.find((entry) => entry.active);
      return active === undefined
        ? { slot: "", sessionId: "0", storageEpoch: 0 }
        : { slot: active.slot, sessionId: "1", storageEpoch: 0 };
    },
    accounts_list() {
      return list(world);
    },
    accounts_add() {
      world.accounts.push({
        slot: "00000000000000ad",
        label: "",
        displayName: null,
        accountId: null,
        hasAvatar: false,
        active: false,
        state: "setup",
        lastFailure: null,
        lastActiveAtMs: null,
        pushWaiting: false,
        autoOpen: false,
        unreadCount: 0,
        whileInactive: "light",
        inactiveEligible: true,
        passwordSealed: false,
      });
      return null;
    },
    accounts_switch({ slot }) {
      const entry = find(slot);
      if (entry === undefined) throw { code: "account_slot_unknown" };
      if (entry.active) throw { code: "account_slot_active" };
      return null;
    },
    accounts_rename({ slot, label }) {
      const entry = find(slot);
      if (entry === undefined) throw { code: "account_slot_unknown" };
      const trimmed = label.trim();
      if ([...trimmed].length > LABEL_MAX_CHARS || CONTROL_CHARACTER.test(trimmed)) {
        throw { code: "account_label_invalid" };
      }
      entry.label = trimmed;
      return list(world);
    },
    accounts_set_auto_open({ slot, enabled }) {
      const entry = find(slot);
      if (entry === undefined) throw { code: "account_slot_unknown" };
      for (const row of world.accounts) row.autoOpen = enabled && row.slot === slot;
      return list(world);
    },
    accounts_set_while_inactive({ slot, mode }) {
      const entry = find(slot);
      if (entry === undefined) throw { code: "account_slot_unknown" };
      if (!entry.inactiveEligible) throw { code: "account_while_inactive_write_failed" };
      entry.whileInactive = mode;
      return list(world);
    },
    accounts_report_unread({ count }) {
      const active = world.accounts.find((entry) => entry.active);
      if (active !== undefined) active.unreadCount = count;
      return null;
    },
    accounts_remove({ slot }) {
      const entry = find(slot);
      if (entry === undefined) throw { code: "account_slot_unknown" };
      if (!entry.active) throw { code: "account_remove_inactive" };
      return null;
    },
    accounts_avatar() {
      return new ArrayBuffer(0);
    },
  };
}
