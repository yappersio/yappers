// #182: one small cache per conversation for the requester's and the friend's share rows.
// Opening the drawer, the dialog or the approval card reads the row; while either side still
// waits on the other, it is read again every couple of seconds. Every command reports a
// failure in a toast and leaves the last known row in place.

import { useEffect } from "react";
import { create } from "zustand";

import { commandErrorCode } from "../../../bridge/commandErrors";
import {
  type DmHistoryShareState,
  approveDmHistoryShare,
  askDmHistoryShare,
  cancelDmHistoryShare,
  declineDmHistoryShare,
  readDmHistoryShareState,
  stopDmHistoryShare,
} from "../../../bridge/dmHistoryShareBridge";
import { commandErrorMessage } from "../../../i18n/commandErrors";
import { preferredLocale } from "../../../i18n/locale";
import { toast } from "../../../shared/ui/overlay/toast";

const POLL_MS = 2_000;

interface Entry {
  state: DmHistoryShareState | null;
  loading: boolean;
}

interface HistoryShareStore {
  byPeer: Record<string, Entry>;
  load(accountId: string, peerAccountId: string): Promise<void>;
  ask(accountId: string, peerAccountId: string, days: number): Promise<void>;
  cancel(accountId: string, peerAccountId: string): Promise<void>;
  approve(accountId: string, peerAccountId: string, requestId: string): Promise<void>;
  decline(accountId: string, peerAccountId: string, requestId: string): Promise<void>;
  stop(accountId: string, peerAccountId: string): Promise<void>;
}

function keyOf(accountId: string, peerAccountId: string): string {
  return `${accountId}:${peerAccountId}`;
}

function report(error: unknown) {
  toast.show({
    tone: "danger",
    title: commandErrorMessage(
      preferredLocale(typeof document === "undefined" ? undefined : [document.documentElement.lang]),
      commandErrorCode(error),
      "messages.controlFailed",
    ),
  });
}

export const useHistoryShareStore = create<HistoryShareStore>((set, get) => ({
  byPeer: {},
  async load(accountId, peerAccountId) {
    const key = keyOf(accountId, peerAccountId);
    const entry = get().byPeer[key];
    set({
      byPeer: {
        ...get().byPeer,
        [key]: { state: entry?.state ?? null, loading: true },
      },
    });
    try {
      const state = await readDmHistoryShareState(peerAccountId);
      set({ byPeer: { ...get().byPeer, [key]: { state, loading: false } } });
    } catch (error) {
      set({
        byPeer: {
          ...get().byPeer,
          [key]: { state: entry?.state ?? null, loading: false },
        },
      });
      report(error);
    }
  },
  async ask(accountId, peerAccountId, days) {
    try {
      await askDmHistoryShare(peerAccountId, days);
      await get().load(accountId, peerAccountId);
    } catch (error) {
      report(error);
      throw error;
    }
  },
  async cancel(accountId, peerAccountId) {
    try {
      await cancelDmHistoryShare(peerAccountId);
      await get().load(accountId, peerAccountId);
    } catch (error) {
      report(error);
      throw error;
    }
  },
  async approve(accountId, peerAccountId, requestId) {
    try {
      await approveDmHistoryShare(peerAccountId, requestId);
      await get().load(accountId, peerAccountId);
    } catch (error) {
      report(error);
      // The request may have ended meanwhile: the card reads the row again rather than stay.
      await get().load(accountId, peerAccountId);
      throw error;
    }
  },
  async decline(accountId, peerAccountId, requestId) {
    try {
      await declineDmHistoryShare(peerAccountId, requestId);
      await get().load(accountId, peerAccountId);
    } catch (error) {
      report(error);
      // The request may have ended meanwhile: the card reads the row again rather than stay.
      await get().load(accountId, peerAccountId);
      throw error;
    }
  },
  async stop(accountId, peerAccountId) {
    try {
      await stopDmHistoryShare(peerAccountId);
      await get().load(accountId, peerAccountId);
    } catch (error) {
      report(error);
      throw error;
    }
  },
}));

/** The conversation's rows, read now and again while `active` and either side is still moving. */
export function useHistoryShare(
  accountId: string | null,
  peerAccountId: string | null,
  active = true,
): DmHistoryShareState | null {
  const key = accountId !== null && peerAccountId !== null ? keyOf(accountId, peerAccountId) : "";
  const entry = useHistoryShareStore((state) => state.byPeer[key]);
  const load = useHistoryShareStore((state) => state.load);
  useEffect(() => {
    if (accountId === null || peerAccountId === null || key === "") return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const read = async () => {
      await load(accountId, peerAccountId);
      if (disposed) return;
      const current = useHistoryShareStore.getState().byPeer[key]?.state;
      const moving =
        current === null ||
        current.outgoing?.state === "asked" ||
        current.outgoing?.state === "getting" ||
        current.incoming?.state === "pending" ||
        current.incoming?.state === "approved" ||
        current.incoming?.state === "sending";
      if (active && moving) timer = setTimeout(() => void read(), POLL_MS);
    };
    void read();
    return () => {
      disposed = true;
      if (timer !== null) clearTimeout(timer);
    };
  }, [accountId, peerAccountId, key, load, active]);
  return entry?.state ?? null;
}

/** Runs a store action and swallows the rethrow its toast already reported. */
export async function quietly(action: Promise<void>): Promise<void> {
  await action.catch(() => undefined);
}
