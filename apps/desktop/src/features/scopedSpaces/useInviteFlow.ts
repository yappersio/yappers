// The invite dialog's hooks (test round 1, wave 3, T41): the Space's invite session
// (`inviteFlowRegistry.ts`) while the dialog is open, who is in the Space, read fresh each time it
// opens so the Friends tab does not offer a member, and the Space's join policy, which decides
// whether the dialog has a Link or code tab and how it words the code (T69).

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { scopedJoinPolicy, type ScopedJoinPolicy } from "../../bridge/scopedJoinBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { fullFromElsewhere, listenForInvalidations } from "../../bridge/stateEvents";
import { useI18n } from "../../i18n/I18nProvider";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { IDLE_INVITE_FLOW_STATE, type InviteFlow, type InviteFlowState } from "./inviteFlow";
import { inviteFlowFor, setInviteFlowWords } from "./inviteFlowRegistry";
import { fetchScopedSpaceMembers } from "./scopedSpaceQueries";
import { scopedMembersKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";

const IDLE_STORE = createStore<InviteFlowState>()(() => IDLE_INVITE_FLOW_STATE);

/** The account on screen, or "" while none is ready. */
export function useLocalAccountId(): string {
  return useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : "",
  );
}

/**
 * The Space's invite session and its state. The session is looked up when the dialog first opens
 * and held after it closes, so the closing animation still shows it; it is attached for as long as
 * the dialog is open (`InviteFlow.attach`).
 */
export function useInviteFlow(
  accountId: string,
  spaceId: string,
  open: boolean,
): { flow: InviteFlow | null; state: InviteFlowState } {
  const { messages } = useI18n();
  const words = messages.inviteFlow;
  useEffect(() => setInviteFlowWords(words), [words]);
  const held = useRef<{ key: string; flow: InviteFlow } | null>(null);
  const key = `${accountId}:${spaceId}`;
  if (open && accountId !== "" && held.current?.key !== key) {
    held.current = { key, flow: inviteFlowFor(accountId, spaceId) };
  }
  const flow = held.current?.key === key ? held.current.flow : null;
  // Before paint, so a reopened dialog never shows the last visit's picker for a frame.
  useLayoutEffect(() => {
    if (!open || flow === null) return undefined;
    return flow.attach();
  }, [open, flow]);
  const state = useStore(flow?.store ?? IDLE_STORE, (current) => current);
  return { flow, state };
}

export interface InviteMembers {
  /** `ready` once the member list has been read (a refresh keeps the last list). */
  phase: "loading" | "ready" | "failed";
  /** Who is in the Space; `null` until it is known. */
  memberIds: ReadonlySet<string> | null;
  retry(): void;
}

/** Who is in the Space, refreshed each time the dialog opens. */
export function useInviteMembers(accountId: string, spaceId: string, open: boolean): InviteMembers {
  const entry = useScopedSpaceQuery(accountId, scopedMembersKey(spaceId));
  const members = entry?.kind === "members" ? entry : null;
  const known = members !== null && (members.status === "ready" || members.members.length > 0);
  const refresh = useCallback(() => {
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId);
  }, [spaceId]);
  useEffect(() => {
    if (open && accountId !== "") refresh();
  }, [accountId, open, refresh]);
  const memberIds = useMemo(
    () => (members !== null && known ? new Set(members.members.map((member) => member.accountId)) : null),
    [known, members],
  );
  return {
    phase: known ? "ready" : members?.status === "error" ? "failed" : "loading",
    memberIds,
    retry: refresh,
  };
}

export type InvitePolicyState =
  | { phase: "loading" }
  | { phase: "ready"; policy: ScopedJoinPolicy }
  | { phase: "failed"; errorCode: string };

const POLICY_LOADING: InvitePolicyState = { phase: "loading" };

/**
 * The Space's join policy while the dialog is open, read when it opens and again whenever the
 * Space changes. An answer for another account or Space, or for an earlier read, never lands.
 */
export function useInviteJoinPolicy(accountId: string, spaceId: string, open: boolean): InvitePolicyState {
  const key = `${accountId}:${spaceId}`;
  const [read, setRead] = useState<{ key: string; state: InvitePolicyState } | null>(null);
  useEffect(() => {
    if (!open || accountId === "") return undefined;
    let live = true;
    let generation = 0;
    let unlisten: (() => void) | null = null;
    const load = () => {
      generation += 1;
      const mine = generation;
      const current = () => live && mine === generation;
      void scopedJoinPolicy(spaceId).then(
        (response) => {
          if (current()) setRead({ key, state: { phase: "ready", policy: response.policy } });
        },
        (error: unknown) => {
          if (current()) setRead({ key, state: { phase: "failed", errorCode: commandErrorCode(error) } });
        },
      );
    };
    load();
    void listenForInvalidations((event) => {
      if (!live || (event.accountId !== null && event.accountId !== accountId)) return;
      if (fullFromElsewhere(event) || event.scopes.some((scope) => scope.kind === "space" && scope.spaceId === spaceId)) {
        load();
      }
    }).then(
      (stop) => {
        if (live) unlisten = stop;
        else stop();
      },
      () => undefined,
    );
    return () => {
      live = false;
      unlisten?.();
    };
  }, [accountId, key, open, spaceId]);
  return read !== null && read.key === key ? read.state : POLICY_LOADING;
}
