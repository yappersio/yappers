import { useEffect, useMemo, useSyncExternalStore } from "react";
import type { DeviceSnapshot } from "../../bridge/backend";
import { getConnectedPeers } from "../../bridge/connectedPeersBridge";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { currentSessions, useCurrentSession, type CurrentSession } from "../../state/session/currentSession";
import { connectedBindingKey } from "./connectedPeersModel";
import { createConnectedPeersQuery, type ConnectedPeersQueryState } from "./connectedPeersQuery";
import { deviceConnectionView, type DeviceConnectionView } from "./deviceConnectionModel";

/** The live reading's pace in a focused window, and while the window is visible but unfocused. */
const POLL_MS = 5_000;
const UNFOCUSED_POLL_MS = 60_000;
const empty: ConnectedPeersQueryState = { status: "idle", snapshot: null, refreshing: false, errorCode: null };
const entries = new Map<string, ReturnType<typeof makeEntry>>();
function networkReady() {
  const load = canonicalStore.getState().loadState;
  return load.kind === "ready" && load.snapshot.backend.network.state === "ready";
}
function makeEntry(session: CurrentSession) {
  const binding = { accountId: session.accountId, localDeviceId: session.localDeviceId, localDeviceGeneration: session.localDeviceGeneration };
  const query = createConnectedPeersQuery(binding, {
    read: getConnectedPeers,
    identity: () => session.current() && networkReady() ? connectedBindingKey(binding) : null,
    subscribeIdentity(listener) {
      const account = canonicalStore.subscribe(listener), identity = currentSessions.subscribe(listener);
      return () => { account(); identity(); };
    },
    visible: () => document.visibilityState !== "hidden",
  });
  let users = 0, timer: ReturnType<typeof setInterval> | null = null;
  /** Polls while visible: every POLL_MS when focused, UNFOCUSED_POLL_MS when not; reads at once unless only focus left. */
  const poll = (read: boolean) => {
    if (timer !== null) clearInterval(timer);
    timer = null;
    if (document.visibilityState === "hidden") return;
    if (read) void query.refresh();
    timer = setInterval(() => void query.refresh(), document.hasFocus() ? POLL_MS : UNFOCUSED_POLL_MS);
  };
  const shown = () => poll(true);
  const blurred = () => poll(false);
  return { query, hold() {
    if (++users === 1) {
      query.start(); shown();
      document.addEventListener("visibilitychange", shown);
      window.addEventListener("focus", shown);
      window.addEventListener("blur", blurred);
    }
    return () => {
      if (--users === 0) {
        if (timer !== null) clearInterval(timer); timer = null;
        document.removeEventListener("visibilitychange", shown);
        window.removeEventListener("focus", shown);
        window.removeEventListener("blur", blurred);
        query.stop();
      }
    };
  }, unused: () => users === 0 };
}

/** One foreground read lane shared by the ledger/map/inspector/Home surfaces. */
export function useDeviceConnections(accountId: string): ConnectedPeersQueryState {
  const session = useCurrentSession();
  const key = session !== null && session.accountId === accountId ? `${connectedBindingKey(session)}:${session.epoch}` : null;
  const entry = useMemo(() => {
    if (key === null || session === null) return null;
    let value = entries.get(key);
    if (value === undefined) {
      for (const [oldKey, old] of entries) if (old.unused()) entries.delete(oldKey);
      value = makeEntry(session); entries.set(key, value);
    }
    return value;
  }, [key]);
  useEffect(() => entry?.hold(), [entry]);
  return useSyncExternalStore(entry?.query.subscribe ?? (() => () => undefined),
    entry?.query.getSnapshot ?? (() => empty), entry?.query.getSnapshot ?? (() => empty));
}

/** One identity-checked connection reading for both the connection cue and last-seen time. */
export function useDeviceConnectionView(accountId: string, device: DeviceSnapshot | null): DeviceConnectionView {
  const session = useCurrentSession();
  const reading = useDeviceConnections(accountId);
  if (device === null || session === null || session.accountId !== accountId) {
    return { state: "unknown", lastSeenMs: null };
  }
  return deviceConnectionView(device, session,
    reading.status === "ready" ? reading.snapshot : null, Date.now());
}
