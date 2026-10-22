import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { commandErrorCode } from "../../bridge/commandErrors";
import { readMirrorSpaces, writeMirrorSpace } from "../../bridge/scopedMirrorBridge";
import { matchesSessionIdentity, nativeSessionKey, type NativeSessionBinding } from "../../bridge/sessionBinding";
import { currentSessions } from "../../state/session/currentSession";
import { deviceRevocationState } from "../devices/deviceRevocationState";

export interface MirrorSpacesState {
  binding: NativeSessionBinding | null; spaces: ReadonlySet<string>;
  requested: { spaceId: string; enabled: boolean } | null; failed: boolean;
}
/** How a mirror change ended: saved, refused for want of the standing to mirror, or not saved. */
export type MirrorSetResult = "saved" | "not_permitted" | "failed";
const empty = (): MirrorSpacesState => ({ binding: null, spaces: new Set(), requested: null, failed: false });
const store = createStore<MirrorSpacesState>()(empty);
let generation = 0, ownerKey: string | null = null, holders = 0;
let release: (() => void) | null = null;
const explained = new Set<string>();
function currentOwner() {
  const session = currentSessions.getSnapshot(), native = deviceRevocationState.getSnapshot();
  if (session === null || !session.current() || (native !== null && (native.revoked || !matchesSessionIdentity(native, session)))) return null;
  return { session, key: `${session.epoch}:${native === null ? "pending-native" : nativeSessionKey(native)}` };
}
function synchronize() {
  const owner = currentOwner(), key = owner?.key ?? null;
  if (ownerKey === key) return;
  ownerKey = key; const mine = ++generation; explained.clear(); store.setState(empty());
  if (owner === null) return;
  void readMirrorSpaces().then(snapshot => {
    if (mine !== generation || !owner.session.current() || !matchesSessionIdentity(snapshot.binding, owner.session)) return;
    const native = deviceRevocationState.getSnapshot();
    if (native !== null && nativeSessionKey(native) !== nativeSessionKey(snapshot.binding)) return;
    store.setState({ binding: snapshot.binding, spaces: new Set(snapshot.spaceIds), failed: !snapshot.saved });
  }).catch(() => { if (mine === generation) store.setState({ failed: true }); });
}
function hold() {
  if (++holders === 1) {
    const session = currentSessions.subscribe(synchronize), native = deviceRevocationState.subscribe(synchronize);
    release = () => { session(); native(); };
    synchronize();
  }
  return () => { if (--holders === 0) { release?.(); release = null; ownerKey = null; generation += 1; explained.clear(); store.setState(empty()); } };
}
export function useMirrorSpaces(): MirrorSpacesState {
  useEffect(hold, []); return useStore(store);
}
export const mirrorSpaces = {
  current(_spaceId: string, accountId?: string) {
    const owner = currentOwner(), binding = store.getState().binding;
    return owner !== null && binding !== null && (accountId === undefined || owner.session.accountId === accountId) && matchesSessionIdentity(binding, owner.session);
  },
  explained(spaceId: string) { return explained.has(spaceId); },
  explain(spaceId: string) { explained.add(spaceId); },
  async set(spaceId: string, enabled: boolean, accountId?: string): Promise<MirrorSetResult> {
    const owner = currentOwner(), state = store.getState(), mine = generation;
    if (owner === null || (accountId !== undefined && owner.session.accountId !== accountId) || state.binding === null || state.requested !== null || !matchesSessionIdentity(state.binding, owner.session)) return "failed";
    store.setState({ requested: { spaceId, enabled }, failed: false });
    try {
      const response = await writeMirrorSpace(state.binding, spaceId, enabled);
      if (mine !== generation || !owner.session.current() || nativeSessionKey(response.binding) !== nativeSessionKey(state.binding)) {
        if (mine === generation) store.setState({ requested: null, failed: true });
        return "failed";
      }
      store.setState({ spaces: new Set(response.spaceIds), requested: null, failed: !response.saved });
      return response.saved ? "saved" : "failed";
    } catch (error) {
      // A refusal for want of the standing saved nothing and changed nothing.
      if (commandErrorCode(error) === "scoped_mirror_not_permitted") {
        if (mine === generation) store.setState({ requested: null });
        return "not_permitted";
      }
      if (mine === generation) store.setState({ requested: null, failed: true });
      return "failed";
    }
  },
  /** The backend dropped `accountId`'s consent for `spaceId` (`scoped-mirror-revoked`): whether that is the current session's, whose list now leaves the Space out. */
  revoked(spaceId: string, accountId: string): boolean {
    const owner = currentOwner();
    if (owner === null || owner.session.accountId !== accountId) return false;
    const spaces = store.getState().spaces;
    if (spaces.has(spaceId)) store.setState({ spaces: new Set([...spaces].filter(id => id !== spaceId)) });
    return true;
  },
};
