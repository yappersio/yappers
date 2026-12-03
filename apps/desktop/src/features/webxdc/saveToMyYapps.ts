// "Save to My Yapps" on a Yapp message (DM, group or Space channel; received or own): keeps a
// copy of the app the message runs in My Yapps, never its state. The ids My Yapps holds (each a
// bundle's BLAKE3, as the instance's `bundleHash`) are read once and kept current by the saves,
// so a Yapp already kept shows "In My Yapps" instead of the action.

import { useEffect, useSyncExternalStore } from "react";

import { myYappsList, myYappsSaveInstance, type MyYapp } from "../../bridge/myYappsBridge";
import { catalogSourceOf } from "./catalogSources";

let saved: ReadonlySet<string> | null = null;
let loading: Promise<void> | null = null;
const listeners = new Set<() => void>();

function publish(next: ReadonlySet<string>): void {
  saved = next;
  for (const listener of listeners) listener();
}

/** Reads the ids My Yapps holds again (after a save, a remove, or once on first use). */
export function refreshSavedYapps(): Promise<void> {
  loading ??= Promise.resolve()
    .then(() => myYappsList())
    .then((list) => publish(new Set(list.yapps.map((yapp) => yapp.id))))
    .catch(() => undefined)
    .finally(() => {
      loading = null;
    });
  return loading;
}

/** The ids My Yapps holds, or null until they are read. */
export function useSavedYappIds(): ReadonlySet<string> | null {
  const ids = useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => saved,
    () => null,
  );
  useEffect(() => {
    if (saved === null) void refreshSavedYapps();
  }, []);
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
 * is one (the host trusts it only if the signed catalog names these exact bytes).
 */
export async function saveToMyYapps(instance: { instance: string }): Promise<MyYapp> {
  const yapp = await myYappsSaveInstance(instance.instance, catalogSourceOf(instance.instance)?.appId ?? null);
  publish(new Set([...(saved ?? []), yapp.id]));
  return yapp;
}

/** Test seam: forget the ids read so far. */
export function resetSavedYappsForTest(): void {
  saved = null;
  loading = null;
}
