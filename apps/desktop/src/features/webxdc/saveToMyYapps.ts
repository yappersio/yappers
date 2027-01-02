// "Save to My Yapps" on a Yapp message (DM, group or Space channel; received or own): keeps a
// copy of the app the message runs in My Yapps, never its state. The ids My Yapps holds (each a
// bundle's BLAKE3, as the instance's `bundleHash`) are read once per account and kept current by
// the saves, so a Yapp already kept shows "In My Yapps" instead of the action.

import { useEffect, useSyncExternalStore } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import { myYappsList, myYappsSaveInstance, type MyYapp } from "../../bridge/myYappsBridge";
import { canonicalStore, useCanonicalStore, type CanonicalState } from "../../state/canonical/canonicalStore";
import { catalogSourceOf } from "./catalogSources";

/** The ids My Yapps holds for one account: another account's never show. */
let saved: { account: string; ids: ReadonlySet<string> } | null = null;
/** The newest load: an older one that settles later publishes nothing. */
let loadGeneration = 0;
const listeners = new Set<() => void>();

/** The account on screen, or "" while none is ready. */
function accountOf(state: CanonicalState): string {
  return state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
    ? state.loadState.snapshot.account.accountId
    : "";
}

function currentAccount(): string {
  return accountOf(canonicalStore.getState());
}

function publish(account: string, ids: ReadonlySet<string>): void {
  saved = { account, ids };
  for (const listener of listeners) listener();
}

/** The ids My Yapps holds for the account on screen, or null until they are read. */
export function savedYappIdsSnapshot(): ReadonlySet<string> | null {
  const account = currentAccount();
  return account !== "" && saved?.account === account ? saved.ids : null;
}

/**
 * Reads the ids My Yapps holds again (after a save, a remove, on first use or on an account
 * switch). Every call starts its own read, so a change made after an earlier read began is never
 * missed; only the newest read publishes, and only for the account it was read for.
 */
export async function refreshSavedYapps(): Promise<void> {
  const generation = ++loadGeneration;
  const account = currentAccount();
  if (account === "") return;
  try {
    const list = await myYappsList();
    if (generation === loadGeneration && currentAccount() === account) {
      publish(account, new Set(list.yapps.map((yapp) => yapp.id)));
    }
  } catch {
    // Left unread: the action waits, and the next refresh reads again.
  }
}

/** The ids My Yapps holds for the account on screen, or null until they are read. */
export function useSavedYappIds(): ReadonlySet<string> | null {
  const account = useCanonicalStore(accountOf);
  const ids = useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    savedYappIdsSnapshot,
    () => null,
  );
  useEffect(() => {
    if (account !== "" && saved?.account !== account) void refreshSavedYapps();
  }, [account]);
  return ids;
}

export type SaveYappState = "unknown" | "save" | "saved";

/** What the action shows for a Yapp whose bundle is `bundleHash`. */
export function saveYappState(ids: ReadonlySet<string> | null, bundleHash: string): SaveYappState {
  if (ids === null) return "unknown";
  return ids.has(bundleHash) ? "saved" : "save";
}

/**
 * Saves `instance`'s app to My Yapps, with the catalog entry this device noted for it when there
 * is one (the host trusts it only if the signed catalog names these exact bytes). The host keeps
 * the copy from this device's own store, so a bundle this device does not hold yet (a received
 * Yapp nobody opened here) is fetched first with `fetchBundle`, as Open fetches it, and the save
 * runs once more.
 */
export async function saveToMyYapps(
  instance: { instance: string; bundleHash: string },
  fetchBundle?: () => Promise<void>,
): Promise<MyYapp> {
  const account = currentAccount();
  const save = () => myYappsSaveInstance(instance.instance, catalogSourceOf(instance)?.appId ?? null);
  const yapp = await save().catch(async (error: unknown) => {
    if (fetchBundle === undefined || commandErrorCode(error) !== "webxdc_bundle_unavailable") throw error;
    await fetchBundle();
    return save();
  });
  if (saved !== null && saved.account === account && currentAccount() === account) {
    publish(account, new Set([...saved.ids, yapp.id]));
  } else {
    void refreshSavedYapps();
  }
  return yapp;
}

/** Test seam: forget the ids read so far. */
export function resetSavedYappsForTest(): void {
  saved = null;
  loadGeneration = 0;
}
