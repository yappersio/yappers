import { groupInfo } from "../../bridge/groupsBridge";
import { requestThreadOpen } from "../../features/scopedSpaces/threads/threadOpenRequest";
import { openChatLock } from "../../bridge/chatLockBridge";
import { chatLockIsLocked, chatLockStore } from "../../features/chatLock/chatLockStore";
import { groupDataSnapshot } from "../../features/groups/groupData";
import { setChatMode } from "../../features/groups/chatPreferences";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { currentSessions } from "../../state/session/currentSession";
// The glue between a clicked system notification and the app's own navigation (test round 1, T5
// follow-up). The facts `openNoticeTarget` judges by are read from the live stores when the click
// arrives, and the conversation opens the way the rest of the app opens it: a channel with the
// Space portal, a friend's messages with the peer portal, a person on the People page. The
// decisions are `openNoticeTarget.ts`'s; this only wires them.

import { useCallback, useRef, type RefObject } from "react";
import { useNavigate } from "react-router";

import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { buildProductRoute, productLocationState } from "../router/routeDescriptors";
import { usePeerTravel, useSpaceTravel } from "../shell/spaceTravel";
import type { NoticeTarget } from "./noticeTarget";
import { readNoticeTargetFacts } from "./noticeTargetFacts";
import { openNoticeTarget, type NoticeTargetOutcome } from "./openNoticeTarget";

/** Returns what to call with the target of a clicked notification. */
export function useNoticeTargetOpener(
  accountId: string,
  locked: RefObject<boolean>,
): (target: NoticeTarget) => NoticeTargetOutcome {
  const { messages } = useI18n();
  const travelToSpace = useSpaceTravel();
  const travelToPeer = usePeerTravel();
  const navigate = useNavigate();
  const openInspector = useUtilityStore((state) => state.openInspector);
  const latest = useRef({ messages, travelToSpace, travelToPeer, navigate, openInspector });
  latest.current = { messages, travelToSpace, travelToPeer, navigate, openInspector };

  return useCallback(
    (target) => {
      const openPeople = () => {
        void latest.current.navigate(buildProductRoute({ kind: "people" }), {
          state: productLocationState(accountId),
        });
      };
      const facts = readNoticeTargetFacts(
        { canonical: canonicalStore, queryStore: scopedSpaceQueryStore },
        accountId,
        locked.current,
      );
      // #173: a locked chat's click raises the host gate first; hidden entries arrive without a
      // target from the host, so this is the visible-entry path.
      const lockedKey = target.kind === "direct"
        ? `dm:${target.peerAccountId}` as const
        : target.kind === "channel"
          ? `group:${target.spaceId}` as const
          : null;
      if (lockedKey !== null && chatLockIsLocked(lockedKey)) {
        const openRoute = () => {
          if (target.kind === "direct") latest.current.travelToPeer({ peerAccountId: target.peerAccountId });
          else if (target.kind === "channel") latest.current.travelToSpace({ spaceId: target.spaceId, channelId: target.channelId });
        };
        void openChatLock({ reason: latest.current.messages.chatLock.nativeReason, usePassword: false })
          .then((session) => {
            chatLockStore.getState().applySession(session);
            openRoute();
          }, openRoute);
        return "opened";
      }
      if (target.kind === "channel" && !facts.locked && (groupDataSnapshot().groups.some(g => g.groupId === target.spaceId && g.textChannelId === target.channelId && !g.archived) || !facts.spaces?.some(s => s.spaceId === target.spaceId))) {
        const captured = currentSessions.getSnapshot();
        void groupInfo(target.spaceId).then(group => {
          if (!captured?.current() || locked.current || group.textChannelId !== target.channelId || group.archived) return;
          void latest.current.navigate(`/messages/groups/${group.groupId}`, {state: productLocationState(accountId)});
        }, () => { if(!captured?.current() || locked.current)return;if(facts.spaces===null){if(isMobileRuntime())setChatMode(accountId,"spaces");latest.current.travelToSpace({spaceId:target.spaceId,channelId:target.channelId});return;}toast.show({tone:"info",title:latest.current.messages.notifications.conversationGone,dedupeKey:"notification-target-gone",owner:"notifications"}); });
        return "opened";
      }
      return openNoticeTarget(target, facts, {
        openChannel: (spaceId, channelId, thread) => {
          if (isMobileRuntime()) setChatMode(accountId, "spaces");
          if (thread !== undefined) requestThreadOpen({ spaceId, channelId, anchor: thread });
          latest.current.travelToSpace({ spaceId, channelId });
        },
        openDirect: (peerAccountId) => { latest.current.travelToPeer({ peerAccountId }); },
        openFriend: (peerAccountId) => {
          openPeople();
          void latest.current.openInspector({
            kind: "conversation-profile",
            target: { accountId, peerAccountId },
            origin: "route-fallback",
          });
        },
        openPeople,
        unavailable: () =>
          toast.show({
            tone: "info",
            title: latest.current.messages.notifications.conversationGone,
            dedupeKey: "notification-target-gone",
            owner: "notifications",
          }),
      });
    },
    [accountId, locked],
  );
}
