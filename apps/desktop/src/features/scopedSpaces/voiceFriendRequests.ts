// Add friend from a voice participant's menu (test round 1, T12): the same request the members
// panel sends (`runMemberFriendRequest`, by the friend code on the person's member card), but
// answered after the menu has closed. A request is on its way for one person at a time -- a
// second choice of Add friend while it is meets no second request -- and its outcome reaches the
// reader wherever they are: a sent request is announced, a refused one raised as a toast with
// the reason.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { AppSnapshot } from "../../bridge/backend";
import { toast } from "../../shared/ui/overlay/toast";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";

import { runMemberFriendRequest, type MemberFriendRequestResult } from "./memberRelation";

/** Whom a friend request is on its way to. */
export interface VoiceFriendRequestState {
  sending: ReadonlySet<string>;
}

/** One Add friend, with the words its outcome is told in. */
export interface VoiceFriendRequest {
  spaceId: string;
  accountId: string;
  /** The name the row shows. */
  name: string;
  /** The reader's profile name, which the request is sent as. */
  localName: string | null;
  onSnapshot(snapshot: AppSnapshot): void;
  text: {
    sent(name: string): string;
    failed(name: string): string;
    error(code: string): string;
    notice(kind: "queued" | "retry_later"): { title: string; description: string };
  };
}

export interface VoiceFriendRequestDependencies {
  request(
    spaceId: string,
    accountId: string,
    localName: string | null,
    onSnapshot: (snapshot: AppSnapshot) => void,
  ): Promise<MemberFriendRequestResult>;
  announce(message: string): void;
  warn(refusal: { title: string; description: string; dedupeKey: string }): void;
}

const productionDependencies: VoiceFriendRequestDependencies = {
  request: (spaceId, accountId, localName, onSnapshot) =>
    runMemberFriendRequest(spaceId, accountId, localName, onSnapshot),
  announce: (message) => announceMessage(message),
  warn: (refusal) => toast.show({ tone: "warning", owner: "voice", ...refusal }),
};

export interface VoiceFriendRequests {
  store: StoreApi<VoiceFriendRequestState>;
  /** Sends the request unless one to the same person is on its way. */
  send(request: VoiceFriendRequest): Promise<void>;
}

export function createVoiceFriendRequests(
  dependencies: VoiceFriendRequestDependencies = productionDependencies,
): VoiceFriendRequests {
  const store = createStore<VoiceFriendRequestState>()(() => ({ sending: new Set<string>() }));

  function mark(accountId: string, sending: boolean): void {
    store.setState((state) => {
      const next = new Set(state.sending);
      if (sending) next.add(accountId);
      else next.delete(accountId);
      return { sending: next };
    });
  }

  async function send(request: VoiceFriendRequest): Promise<void> {
    const { accountId, name, text } = request;
    if (store.getState().sending.has(accountId)) return;
    mark(accountId, true);
    let result: MemberFriendRequestResult;
    try {
      result = await dependencies.request(
        request.spaceId,
        accountId,
        request.localName,
        request.onSnapshot,
      );
    } finally {
      mark(accountId, false);
    }
    if (result.notice !== null) {
      dependencies.warn({
        ...text.notice(result.notice),
        dedupeKey: `voice-friend-request:${accountId}`,
      });
      return;
    }
    if (result.errorCode === null) {
      dependencies.announce(text.sent(name));
      return;
    }
    dependencies.warn({
      title: text.failed(name),
      description: text.error(result.errorCode),
      dedupeKey: `voice-friend-request:${accountId}`,
    });
  }

  return { store, send };
}

export const voiceFriendRequests = createVoiceFriendRequests();

/** Whether a friend request to `accountId` is on its way. */
export function useVoiceFriendRequestSending(accountId: string): boolean {
  return useStore(voiceFriendRequests.store, (state) => state.sending.has(accountId));
}
