// The friend codes (plan slice FF1, R-FRIEND-1) for the account on screen.
// The short code: the first read makes it and publishes the friend invite
// behind it, after which this device's Space member cards carry it, so
// People revalidates on entry, and
// reads it again quietly every `FRIEND_CODE_REFRESH_MS` (it changes every
// day); Change code replaces it. The permanent code (QR, link): read when
// first shown; Change link replaces it. An answer for an account no longer
// on screen never lands. A locked app asks for neither (each read publishes a
// fresh invite, which the host refuses while locked): the shown code stays and
// the card reads again at the unlock; the host's republisher keeps live codes
// resolvable meanwhile.

import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { commandErrorCode } from "../../bridge/backend";
import {
  friendShortCode,
  permanentFriendCode,
  rotateFriendShortCode,
  rotatePermanentFriendCode,
} from "../../bridge/shortCodesBridge";
import { appLockPhaseOf, appLockStore } from "../lock/appLockStore";

/** How often a shown short code is read again: well within the hour a code keeps at least. */
export const FRIEND_CODE_REFRESH_MS = 20 * 60 * 1_000;

export type FriendCodeEntry =
  | { accountId: string; phase: "loading" }
  | { accountId: string; phase: "ready"; code: string }
  | { accountId: string; phase: "failed"; errorCode: string };

export const friendCodeStore = createStore<{ entry: FriendCodeEntry | null }>(() => ({
  entry: null,
}));

let requestGeneration = 0;

/** The app is locked while mounted: no code is asked for until the unlock. */
function appLocked(): boolean {
  return appLockPhaseOf(appLockStore.getState()) === "locked";
}
let rotatingGeneration: number | null = null;

function isCurrent(accountId: string, generation: number): boolean {
  return (
    generation === requestGeneration && friendCodeStore.getState().entry?.accountId === accountId
  );
}

export function adoptFriendCode(accountId: string, code: string): void {
  requestGeneration++;
  friendCodeStore.setState({ entry: { accountId, phase: "ready", code } });
}

/** Screen entry revalidates a ready code; concurrent initial reads share their pending request. */
export async function loadFriendCode(accountId: string, retry = false): Promise<void> {
  if (appLocked()) return;
  const entry = friendCodeStore.getState().entry;
  if (!retry && entry?.accountId === accountId) {
    if (entry.phase === "loading") return;
    if (entry.phase === "ready") return refreshFriendCode(accountId);
  }
  friendCodeStore.setState({ entry: { accountId, phase: "loading" } });
  const generation = ++requestGeneration;
  try {
    const { code } = await friendShortCode();
    if (isCurrent(accountId, generation)) adoptFriendCode(accountId, code);
  } catch (error) {
    if (isCurrent(accountId, generation)) {
      friendCodeStore.setState({
        entry: { accountId, phase: "failed", errorCode: commandErrorCode(error) },
      });
    }
  }
}

/**
 * Replaces the code; the old one stops resolving within minutes. Resolves to
 * the refusal's error code, else null.
 */
export async function rotateFriendCode(accountId: string): Promise<string | null> {
  const generation = ++requestGeneration;
  rotatingGeneration = generation;
  try {
    const { code } = await rotateFriendShortCode();
    if (isCurrent(accountId, generation)) adoptFriendCode(accountId, code);
    return null;
  } catch (error) {
    return commandErrorCode(error);
  } finally {
    if (rotatingGeneration === generation) rotatingGeneration = null;
  }
}

/**
 * Reads a shown code again without a loader, as its day runs out (see the
 * top of this file); an unverifiable code is hidden after a failed refresh.
 */
export async function refreshFriendCode(accountId: string): Promise<void> {
  if (appLocked()) return;
  const entry = friendCodeStore.getState().entry;
  if (rotatingGeneration === requestGeneration || entry === null ||
    entry.accountId !== accountId || entry.phase !== "ready") return;
  const generation = ++requestGeneration;
  try {
    const { code } = await friendShortCode();
    if (isCurrent(accountId, generation)) adoptFriendCode(accountId, code);
  } catch (error) {
    if (isCurrent(accountId, generation)) friendCodeStore.setState({
      entry: { accountId, phase: "failed", errorCode: commandErrorCode(error) },
    });
  }
}

/** The entry for `accountId`, or null while another account's (or none) is held. */
export function useFriendCode(accountId: string): FriendCodeEntry | null {
  return useStore(friendCodeStore, (state) =>
    state.entry !== null && state.entry.accountId === accountId ? state.entry : null,
  );
}

export const permanentFriendCodeStore = createStore<{ entry: FriendCodeEntry | null }>(() => ({
  entry: null,
}));

function permanentIsCurrent(accountId: string): boolean {
  return permanentFriendCodeStore.getState().entry?.accountId === accountId;
}

/** Reads the permanent code for `accountId` unless it is already read or on its way. */
export async function loadPermanentFriendCode(accountId: string, retry = false): Promise<void> {
  if (appLocked()) return;
  const entry = permanentFriendCodeStore.getState().entry;
  if (!retry && entry !== null && entry.accountId === accountId && entry.phase !== "failed") return;
  permanentFriendCodeStore.setState({ entry: { accountId, phase: "loading" } });
  try {
    const { code } = await permanentFriendCode();
    if (permanentIsCurrent(accountId)) {
      permanentFriendCodeStore.setState({ entry: { accountId, phase: "ready", code } });
    }
  } catch (error) {
    if (permanentIsCurrent(accountId)) {
      permanentFriendCodeStore.setState({
        entry: { accountId, phase: "failed", errorCode: commandErrorCode(error) },
      });
    }
  }
}

/**
 * Replaces the permanent code; the old one stops resolving within minutes.
 * Resolves to the refusal's error code, else null.
 */
export async function rotatePermanentCode(accountId: string): Promise<string | null> {
  try {
    const { code } = await rotatePermanentFriendCode();
    if (permanentIsCurrent(accountId)) {
      permanentFriendCodeStore.setState({ entry: { accountId, phase: "ready", code } });
    }
    return null;
  } catch (error) {
    return commandErrorCode(error);
  }
}

/** The permanent code's entry for `accountId`, or null while none of it is held. */
export function usePermanentFriendCode(accountId: string): FriendCodeEntry | null {
  return useStore(permanentFriendCodeStore, (state) =>
    state.entry !== null && state.entry.accountId === accountId ? state.entry : null,
  );
}
