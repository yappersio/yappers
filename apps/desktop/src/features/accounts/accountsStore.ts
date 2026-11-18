// The account switcher's list (#156): the registry rows, read through the
// bridge; a rename or a removal replaces them. The page reloads at every
// switch, so no row of an account that is closing stays mounted here.

import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { accountsList, type AccountSlotEntry } from "../../bridge/accountsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";

interface AccountsState {
  /** `null` until the first read answers. */
  entries: AccountSlotEntry[] | null;
  loading: boolean;
  /** The last read's typed code, or null. */
  error: string | null;
}

export const accountsStore = createStore<AccountsState>()(() => ({
  entries: null,
  loading: false,
  error: null,
}));

let generation = 0;

/** Reads the registry rows; a late answer cannot replace a newer one. */
export async function loadAccounts(): Promise<void> {
  const current = ++generation;
  accountsStore.setState({ loading: true, error: null });
  try {
    const entries = await accountsList();
    if (current !== generation) return;
    accountsStore.setState({ entries, loading: false });
  } catch (error) {
    if (current !== generation) return;
    accountsStore.setState({ loading: false, error: commandErrorCode(error) });
  }
}

/** Replaces the rows with an answer a rename or a removal already carried. */
export function applyAccounts(entries: AccountSlotEntry[]): void {
  generation += 1;
  accountsStore.setState({ entries, loading: false, error: null });
}

export function useAccounts(): AccountsState {
  return useStore(accountsStore);
}
