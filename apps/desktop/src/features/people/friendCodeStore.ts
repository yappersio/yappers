// The personal friend code (plan slice FF1) for the account on screen. The
// first read makes the code and publishes the friend invite behind it, after
// which this device's Space member cards carry it, so People asks once per
// account and session rather than on every visit; Change code replaces it.
// An answer for an account no longer on screen never lands.

import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { commandErrorCode } from "../../bridge/backend";
import { friendShortCode, rotateFriendShortCode } from "../../bridge/shortCodesBridge";

export type FriendCodeEntry =
  | { accountId: string; phase: "loading" }
  | { accountId: string; phase: "ready"; code: string }
  | { accountId: string; phase: "failed"; errorCode: string };

export const friendCodeStore = createStore<{ entry: FriendCodeEntry | null }>(() => ({
  entry: null,
}));

function isCurrent(accountId: string): boolean {
  return friendCodeStore.getState().entry?.accountId === accountId;
}

function setReady(accountId: string, code: string): void {
  friendCodeStore.setState({ entry: { accountId, phase: "ready", code } });
}

/** Reads the code for `accountId` unless it is already read or on its way; `retry` reads again. */
export async function loadFriendCode(accountId: string, retry = false): Promise<void> {
  const entry = friendCodeStore.getState().entry;
  if (!retry && entry !== null && entry.accountId === accountId && entry.phase !== "failed") return;
  friendCodeStore.setState({ entry: { accountId, phase: "loading" } });
  try {
    const { code } = await friendShortCode();
    if (isCurrent(accountId)) setReady(accountId, code);
  } catch (error) {
    if (isCurrent(accountId)) {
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
  try {
    const { code } = await rotateFriendShortCode();
    if (isCurrent(accountId)) setReady(accountId, code);
    return null;
  } catch (error) {
    return commandErrorCode(error);
  }
}

/** The entry for `accountId`, or null while another account's (or none) is held. */
export function useFriendCode(accountId: string): FriendCodeEntry | null {
  return useStore(friendCodeStore, (state) =>
    state.entry !== null && state.entry.accountId === accountId ? state.entry : null,
  );
}
