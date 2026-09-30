import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import { uiSound } from "../../app/sounds/uiSounds";
import type {
  ContactSnapshot,
  FriendControlResponse,
} from "../../bridge/backend";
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
  relationship: RelationshipMutationSession;
  relationshipGeneration: number;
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
  /** Closes a settled or failed request's outcome (its Dismiss); a pending one stays. */
  dismiss(accountId: string): boolean;
  beginRelationship(
    accountId: string,
    contactAccountId: string,
    action: RelationshipAction,
    startingState: ContactSnapshot["state"],
  ): number;
  claimRelationship(
    accountId: string,
    contactAccountId: string,
    action: RelationshipAction,
    startingState: ContactSnapshot["state"],
  ): RelationshipMutationClaim;
  isRelationshipCurrent(
    accountId: string,
    contactAccountId: string,
    generation: number,
  ): boolean;
  settleRelationship(
    accountId: string,
    contactAccountId: string,
    generation: number,
  ): boolean;
  failRelationship(
    accountId: string,
    contactAccountId: string,
    generation: number,
    errorCode: string,
  ): boolean;
  completeRelationship(
    accountId: string,
    contactAccountId: string,
    generation: number,
  ): boolean;
  abandonRelationship(
    accountId: string,
    contactAccountId: string,
    generation: number,
  ): boolean;
  reconcileRelationship(
    accountId: string,
    contacts: readonly ContactSnapshot[],
  ): void;
}

export type PeopleSessionStore = StoreApi<PeopleSessionState>;

export type RelationshipAction = "accept" | "ignore" | "block";

export interface RelationshipMutationSession {
  generation: number;
  phase: "idle" | "pending" | "awaiting_canonical" | "error";
  accountId: string | null;
  contactAccountId: string | null;
  action: RelationshipAction | null;
  startingState: ContactSnapshot["state"] | null;
  errorCode: string | null;
}

/**
 * Owns one exact pending relationship generation. Callers must terminally
 * complete, fail, or abandon it; stale claims cannot change a newer session.
 */
export interface RelationshipMutationClaim {
  readonly accountId: string;
  readonly contactAccountId: string;
  readonly generation: number;
  isPending(): boolean;
  complete(): boolean;
  fail(errorCode: string): boolean;
  abandon(): boolean;
}

export const initialRelationshipMutationSession: RelationshipMutationSession = {
  generation: 0,
  phase: "idle",
  accountId: null,
  contactAccountId: null,
  action: null,
  startingState: null,
  errorCode: null,
};

export function createPeopleSessionStore(): PeopleSessionStore {
  return createStore<PeopleSessionState>()((set, get) => ({
    accountId: null,
    request: initialFriendRequestSession,
    relationship: initialRelationshipMutationSession,
    relationshipGeneration: 0,
    activate: (accountId) => {
      if (get().accountId === accountId) return;
      set({
        accountId,
        request: initialFriendRequestSession,
        relationship: initialRelationshipMutationSession,
      });
    },
    deactivate: (accountId) => {
      if (get().accountId !== accountId) return;
      set({
        accountId: null,
        request: initialFriendRequestSession,
        relationship: initialRelationshipMutationSession,
      });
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
      // The request went out (or is queued to): a sent request is heard.
      uiSound("friendRequestSent");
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
    dismiss: (accountId) => {
      const state = get();
      if (state.accountId !== accountId) return false;
      if (state.request.phase !== "settled" && state.request.phase !== "failed") return false;
      set({ request: abandonFriendRequest(state.request) });
      return true;
    },
    beginRelationship: (
      accountId,
      contactAccountId,
      action,
      startingState,
    ) => {
      const generation = get().relationshipGeneration + 1;
      set({
        accountId,
        relationshipGeneration: generation,
        relationship: {
          generation,
          phase: "pending",
          accountId,
          contactAccountId,
          action,
          startingState,
          errorCode: null,
        },
      });
      return generation;
    },
    claimRelationship: (accountId, contactAccountId, action, startingState) => {
      const generation = get().beginRelationship(
        accountId,
        contactAccountId,
        action,
        startingState,
      );
      return {
        accountId,
        contactAccountId,
        generation,
        isPending: () =>
          get().isRelationshipCurrent(
            accountId,
            contactAccountId,
            generation,
          ),
        complete: () =>
          get().completeRelationship(
            accountId,
            contactAccountId,
            generation,
          ),
        fail: (errorCode) =>
          get().failRelationship(
            accountId,
            contactAccountId,
            generation,
            errorCode,
          ),
        abandon: () =>
          get().abandonRelationship(
            accountId,
            contactAccountId,
            generation,
          ),
      };
    },
    isRelationshipCurrent: (accountId, contactAccountId, generation) => {
      const relationship = get().relationship;
      return (
        get().accountId === accountId &&
        relationship.accountId === accountId &&
        relationship.contactAccountId === contactAccountId &&
        relationship.generation === generation &&
        relationship.phase === "pending"
      );
    },
    settleRelationship: (accountId, contactAccountId, generation) => {
      const state = get();
      if (
        !state.isRelationshipCurrent(
          accountId,
          contactAccountId,
          generation,
        )
      ) {
        return false;
      }
      set({
        relationship: {
          ...state.relationship,
          phase: "awaiting_canonical",
        },
      });
      // The backend accepted the request: the new friendship is heard, ahead of the snapshot.
      if (state.relationship.action === "accept") uiSound("friendRequestAccepted");
      return true;
    },
    failRelationship: (
      accountId,
      contactAccountId,
      generation,
      errorCode,
    ) => {
      const state = get();
      if (
        !state.isRelationshipCurrent(
          accountId,
          contactAccountId,
          generation,
        )
      ) {
        return false;
      }
      set({
        relationship: {
          ...state.relationship,
          phase: "error",
          errorCode,
        },
      });
      return true;
    },
    completeRelationship: (accountId, contactAccountId, generation) => {
      const state = get();
      if (
        !state.isRelationshipCurrent(
          accountId,
          contactAccountId,
          generation,
        )
      ) {
        return false;
      }
      set({
        relationship: {
          ...initialRelationshipMutationSession,
          generation,
        },
      });
      return true;
    },
    abandonRelationship: (accountId, contactAccountId, generation) => {
      const state = get();
      if (
        !state.isRelationshipCurrent(
          accountId,
          contactAccountId,
          generation,
        )
      ) {
        return false;
      }
      set({
        relationship: {
          ...initialRelationshipMutationSession,
          generation,
        },
      });
      return true;
    },
    reconcileRelationship: (accountId, contacts) => {
      const state = get();
      const relationship = state.relationship;
      if (
        state.accountId !== accountId ||
        relationship.accountId !== accountId ||
        relationship.contactAccountId === null ||
        relationship.startingState === null ||
        relationship.phase === "idle" ||
        relationship.phase === "error"
      ) {
        return;
      }
      const contact = contacts.find(
        (candidate) =>
          candidate.accountId === relationship.contactAccountId,
      );
      if (
        contact === undefined ||
        contact.state !== relationship.startingState
      ) {
        set({
          relationship: {
            ...initialRelationshipMutationSession,
            generation: relationship.generation,
          },
        });
      }
    },
  }));
}

export const peopleSessionStore = createPeopleSessionStore();

export function usePeopleSessionStore<Selected>(
  selector: (state: PeopleSessionState) => Selected,
): Selected {
  return useStore(peopleSessionStore, selector);
}
