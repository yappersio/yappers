import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { FriendControlResponse } from "../../bridge/backend";
import {
  abandonFriendRequest,
  beginFriendRequest,
  failFriendRequest,
  initialFriendRequestSession,
  settleFriendRequest,
  type FriendRequestSession,
} from "./friendRequestSession";

export interface PeopleSessionState {
  accountId: string | null;
  request: FriendRequestSession;
  activate(accountId: string): void;
  deactivate(accountId: string): void;
  begin(accountId: string): number;
  isCurrent(accountId: string, generation: number): boolean;
  settle(
    accountId: string,
    generation: number,
    response: FriendControlResponse,
  ): boolean;
  fail(accountId: string, generation: number, errorCode: string): boolean;
  abandon(accountId: string, generation: number): boolean;
}

export type PeopleSessionStore = StoreApi<PeopleSessionState>;

export function createPeopleSessionStore(): PeopleSessionStore {
  return createStore<PeopleSessionState>()((set, get) => ({
    accountId: null,
    request: initialFriendRequestSession,
    activate: (accountId) => {
      if (get().accountId === accountId) return;
      set({ accountId, request: initialFriendRequestSession });
    },
    deactivate: (accountId) => {
      if (get().accountId !== accountId) return;
      set({ accountId: null, request: initialFriendRequestSession });
    },
    begin: (accountId) => {
      const current =
        get().accountId === accountId
          ? get().request
          : initialFriendRequestSession;
      const request = beginFriendRequest(current);
      set({ accountId, request });
      return request.generation;
    },
    isCurrent: (accountId, generation) => {
      const state = get();
      return (
        state.accountId === accountId &&
        state.request.generation === generation &&
        state.request.phase === "pending"
      );
    },
    settle: (accountId, generation, response) => {
      const state = get();
      if (!state.isCurrent(accountId, generation)) return false;
      set({
        request: settleFriendRequest(state.request, generation, response),
      });
      return true;
    },
    fail: (accountId, generation, errorCode) => {
      const state = get();
      if (!state.isCurrent(accountId, generation)) return false;
      set({
        request: failFriendRequest(
          state.request,
          generation,
          errorCode,
        ),
      });
      return true;
    },
    abandon: (accountId, generation) => {
      const state = get();
      if (!state.isCurrent(accountId, generation)) return false;
      set({ request: abandonFriendRequest(state.request) });
      return true;
    },
  }));
}

export const peopleSessionStore = createPeopleSessionStore();

export function usePeopleSessionStore<Selected>(
  selector: (state: PeopleSessionState) => Selected,
): Selected {
  return useStore(peopleSessionStore, selector);
}
