import { useEffect, useRef } from "react";
import { useNavigate } from "react-router";

import { openYappLinkAdd } from "../../features/webxdc/webxdcStore";
import {
  buildConversationRoute,
  buildProductRoute,
  productLocationState,
} from "../router/routeDescriptors";
import type { LoadState } from "../../state/canonical/canonicalStore";
import { useI18n } from "../../i18n/I18nProvider";
import { feedbackStore } from "../../state/utility/feedbackStore";
import {
  utilityStore,
  useUtilityStore,
} from "../../state/utility/utilityStore";
import {
  clearFriendRequestPrefill,
  setFriendRequestPrefill,
} from "./friendRequestPrefill";
import { openIntentCoordinator } from "./OpenIntentCoordinator";
import { openScopedSpaceJoin } from "./scopedJoinLinkPrefill";
import type { AppOpenIntent, OpenIntentRejection } from "./types";

export function OpenIntentGateOwner({
  state,
  locked,
}: {
  state: LoadState;
  /**
   * The app lock covers the app (test round 1, T30): intents wait, as they do while the app
   * launches, and are dispatched once it is unlocked -- none opens a dialog behind the lock.
   */
  locked: boolean;
}) {
  const lastAccountId = useRef<string | null>(null);
  // Set once, as the lock arrives: a launching gate set again would drop what is waiting.
  useEffect(() => {
    if (locked) openIntentCoordinator.setGate({ mode: "launching" });
  }, [locked]);
  useEffect(() => {
    if (locked) return;
    if (state.kind !== "ready") {
      clearFriendRequestPrefill();
      feedbackStore.getState().reset();
      lastAccountId.current = null;
      openIntentCoordinator.setGate({ mode: "launching" });
      return;
    }
    const { account } = state.snapshot;
    if (account.state === "uninitialized") {
      clearFriendRequestPrefill();
      feedbackStore.getState().reset();
      lastAccountId.current = null;
      openIntentCoordinator.setGate({ mode: "uninitialized" });
    } else if (account.state === "recovery_required") {
      clearFriendRequestPrefill();
      feedbackStore.getState().reset();
      lastAccountId.current = null;
      openIntentCoordinator.setGate({ mode: "recovery" });
    } else {
      if (lastAccountId.current !== account.accountId) {
        clearFriendRequestPrefill();
        feedbackStore.getState().reset();
      }
      lastAccountId.current = account.accountId;
      if (account.backupPending) {
        clearFriendRequestPrefill();
        openIntentCoordinator.setGate({ mode: "backup-pending" });
        return;
      }
      openIntentCoordinator.setGate({
        mode: "ready",
        accountId: account.accountId,
        contacts: account.contacts,
      });
    }
  }, [state, locked]);
  return null;
}

export function OpenIntentDispatcher({
  accountId,
  revision,
}: {
  accountId: string;
  revision: number;
}) {
  const navigate = useNavigate();
  const { messages } = useI18n();
  const openInspector = useUtilityStore((state) => state.openInspector);
  const openModal = useUtilityStore((state) => state.openModal);
  const modal = useUtilityStore((state) => state.modal);
  const friendModalWasOpen = useRef(false);

  useEffect(() => {
    const friendModalIsOpen =
      modal.status === "open" &&
      modal.descriptor.kind === "friend-request" &&
      modal.descriptor.target.accountId === accountId;
    if (friendModalWasOpen.current && !friendModalIsOpen) {
      clearFriendRequestPrefill(accountId);
    }
    friendModalWasOpen.current = friendModalIsOpen;
  }, [accountId, modal]);

  useEffect(
    () =>
      openIntentCoordinator.registerHandlers({
        onIntent(intent) {
          dispatchIntent(
            intent,
            accountId,
            navigate,
            openInspector,
            openModal,
          );
        },
        onRejected(reason) {
          publishRejection(
            accountId,
            revision,
            reason,
            messages.feedback.openIntentRejected,
          );
        },
        onClearEphemeral() {
          clearFriendRequestPrefill();
          const modal = utilityStore.getState().modal;
          if (
            modal.status === "open" &&
            modal.descriptor.kind === "friend-request"
          ) {
            utilityStore
              .getState()
              .closeModal(modal.sessionId, "invalid-target-or-system");
          }
        },
      }),
    [
      accountId,
      messages.feedback.openIntentRejected,
      navigate,
      openInspector,
      openModal,
      revision,
    ],
  );
  return null;
}

function dispatchIntent(
  intent: AppOpenIntent,
  accountId: string,
  navigate: ReturnType<typeof useNavigate>,
  openInspector: ReturnType<typeof utilityStore.getState>["openInspector"],
  openModal: ReturnType<typeof utilityStore.getState>["openModal"],
): void {
  const state = productLocationState(accountId);
  switch (intent.kind) {
    case "navigate":
      void navigate(buildProductRoute(intent.route), { state });
      return;
    case "open-person":
      void navigate(buildProductRoute({ kind: "people" }), { state });
      void openInspector({
        kind: "conversation-profile",
        target: { accountId, peerAccountId: intent.accountId },
        origin: "route-fallback",
      });
      return;
    case "open-message":
      void navigate(buildConversationRoute(intent.accountId), { state });
      return;
    case "add-friend":
      setFriendRequestPrefill(accountId, intent.invite);
      void navigate(buildProductRoute({ kind: "people" }), { state });
      if (
        !openModal({
          kind: "friend-request",
          target: { accountId },
          origin: "route-fallback",
        })
      ) {
        clearFriendRequestPrefill(accountId);
      }
      return;
    case "join-space":
      openScopedSpaceJoin(accountId, intent.link, navigate);
      return;
    case "add-yapp":
      openYappLinkAdd(intent.src);
      return;
  }
}

function publishRejection(
  accountId: string,
  revision: number,
  reason: OpenIntentRejection,
  announcement: string,
): void {
  feedbackStore.getState().publish(
    {
      owner: {
        accountId,
        surface: "route",
        targetId: "open-intent",
        generation: revision,
      },
      placement: "route",
      tone: "danger",
      message: "open-intent-rejected",
      code: reason,
      retry: null,
      policy: {
        durability: "persistent",
        dismissal: "explicit-only",
      },
    },
    announcement,
  );
}
