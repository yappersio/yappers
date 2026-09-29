// The parts of the canonical account snapshot the notification watchers read: the reader's profile
// name and contacts, for the account the run belongs to (nothing while the snapshot is loading, not
// ready, or of another account).

import type { ContactSnapshot } from "../../bridge/backend";
import type { CanonicalStore } from "../../state/canonical/canonicalStore";

export interface ReadAccount {
  /** The reader's own profile name, when set. */
  displayName: string | null;
  contacts: readonly ContactSnapshot[];
}

export function readReadyAccount(canonical: CanonicalStore, accountId: string): ReadAccount | null {
  const loadState = canonical.getState().loadState;
  if (loadState.kind !== "ready") return null;
  const account = loadState.snapshot.account;
  if (account.state !== "ready" || account.accountId !== accountId) return null;
  return { displayName: account.profile?.displayName ?? null, contacts: account.contacts };
}
