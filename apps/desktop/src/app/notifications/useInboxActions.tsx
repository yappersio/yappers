import { useEffect, useRef, useState } from "react";
import { requestThreadOpen } from "../../features/scopedSpaces/threads/threadOpenRequest";
import { useNavigate } from "react-router";
import { acceptContact, ignoreContact } from "../../bridge/contactsBridge";
import { rememberContactProfile } from "../../features/people/knownContactProfiles";
import { scopedApproveJoinRequest, scopedDenyJoinRequest } from "../../bridge/scopedJoinBridge";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import {
  buildConversationRoute,
  buildSpaceChannelRoute,
  buildSpaceRoute,
  productLocationState,
} from "../router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import {
  applyBackupBuddyStatus,
  backupBuddyStore,
} from "../../features/backup/backupBuddyStore";
import { setBuddyTrust } from "../../features/backup/backupBuddyActions";
import { backupTrustNotice } from "../../features/backup/backupBuddyModel";
import { useBackupBuddyCopy } from "../../features/backup/backupBuddyCopy";
import { useRootPassword } from "../../features/lock/useRootPassword";
import { backUpToBuddies } from "../../features/settings/accountStateExport";
import { refreshScopedJoins } from "../../features/scopedSpaces/useScopedJoinsOwner";
import { fetchScopedJoinRequests } from "../../features/scopedSpaces/scopedSpaceQueries";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { scopedJoinRequestsKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { startDmCall } from "../../features/messages/calls/dmCallActions";
import { dmCallStore } from "../../features/messages/calls/dmCallStore";
import { acknowledgeInbox, inboxStore, recordInboxOutcome } from "./inboxStore";
import type { InboxItem } from "./inboxModel";
import { inboxCopy } from "./inboxCopy";
import { callBackVideo } from "./inboxRowPresentation";
import { cameraAvailableNow } from "../../features/calls/cameraHooks";
import { reportStore } from "../../features/reporting/reportStore";

export function useInboxActions(accountId: string, onNavigate: () => void) {
  const [busy, setBusy] = useState<string | null>(null);
  const { locale, preference } = useI18n();
  const text = inboxCopy(locale);
  const buddyText = useBackupBuddyCopy();
  const navigate = useNavigate(),
    confirm = useConfirm();
  const password = useRootPassword(accountId);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  function jump(item: InboxItem) {
    const source = item.source;
    let path = "/people";
    if (source.type === "channel" || source.type === "thread") path = buildSpaceChannelRoute(source.space, source.channel);
    else if (source.type === "report") {
      path = buildSpaceRoute(source.space);
      reportStore.getState().openQueue(accountId, source.space);
    } else if (source.type === "direct" || source.type === "invite" || source.type === "call")
      path = buildConversationRoute(source.peer);
    else if (source.type === "join") path = buildSpaceRoute(source.space);
    else if (source.type === "ownJoin")
      path = source.verdict === "approved" ? buildSpaceRoute(source.space) : "/spaces";
    else if (source.type === "status") path = source.route;
    if (source.type === "thread") {
      requestThreadOpen({ spaceId: source.space, channelId: source.channel, anchor: source.thread });
    }
    onNavigate();
    acknowledgeInbox(item.id);
    inboxStore.setState({ open: false });
    void navigate(path, {
      state: {
        ...productLocationState(accountId),
        ...(source.type === "channel" ? { jumpToOperationId: source.message } : {}),
        ...((source.type === "direct" || source.type === "invite") && source.delivery
          ? { jumpToDeliveryId: source.delivery }
          : {}),
      },
    });
  }
  async function act(item: InboxItem, actor: string, negative = false) {
    if (busy) return;
    const source = item.source;
    if (source.type === "report") {
      jump(item);
      return;
    }
    if (source.type === "buddy") {
      if (negative) { recordInboxOutcome(item.id, "dismissed"); return; }
      // The request is one action: Accept asks for the root password (when one is set) and
      // trusts the friend back here, with no second sheet or confirmation.
      const secret = await password.request();
      if (secret === null || !alive.current) return;
      setBusy(item.id);
      try {
        const next = await setBuddyTrust(accountId, source.peer, true, secret);
        if (!alive.current || backupBuddyStore.getState().accountId !== accountId) return;
        applyBackupBuddyStatus(accountId, next.status);
        recordInboxOutcome(item.id, "accepted");
        const notice = backupTrustNotice(next.outcome);
        if (notice === null) toast.show({ tone: "positive", title: buddyText.done });
        else toast.show({ tone: "info", title: buddyText[notice] });
      } catch {
        if (alive.current) toast.show({ tone: "danger", title: buddyText.failed });
      } finally {
        if (alive.current) setBusy(null);
      }
      return;
    }
    if (source.type === "call") {
      setBusy(item.id);
      try {
        await startDmCall(dmCallStore, source.peer, callBackVideo(source.video, cameraAvailableNow()));
      } catch {
        toast.show({ tone: "danger", title: text.failed });
      } finally {
        if (alive.current) setBusy(null);
      }
      return;
    }
    if (source.type === "status" && item.kind === "backupStale") {
      const secret = await password.request();
      if (secret === null) return;
      setBusy(item.id);
      try {
        const status = await backUpToBuddies(accountId, preference, secret);
        if (alive.current && backupBuddyStore.getState().accountId === accountId)
          applyBackupBuddyStatus(accountId, status);
      } catch {
        toast.show({ tone: "danger", title: text.failed });
      } finally {
        if (alive.current) setBusy(null);
      }
      return;
    }
    const result = await confirm({
      title: negative ? text.decline : source.type === "join" ? text.approve : text.accept,
      description: text.confirmRequest(actor, item.context),
      confirmLabel: negative ? text.decline : source.type === "join" ? text.approve : text.accept,
      tone: negative ? "danger" : "neutral",
      target: {
        key: item.id,
        isCurrent: () =>
          inboxStore.getState().accountId === accountId &&
          inboxStore
            .getState()
            .document.items.some((entry) => entry.id === item.id && !entry.outcome),
        invalidatedMessage: text.outcome("handled"),
      },
    });
    if (result.status !== "confirmed" || !alive.current) return;
    if (!negative && source.type === "friend") {
      const load = canonicalStore.getState().loadState;
      const contact = load.kind === "ready" && load.snapshot.account.state === "ready"
        ? load.snapshot.account.contacts.find((entry) => entry.accountId === source.peer)
        : undefined;
      if (contact !== undefined) rememberContactProfile(accountId, contact);
    }
    setBusy(item.id);
    try {
      if (source.type === "friend") {
        const snapshot = negative
          ? await ignoreContact(source.peer, source.requestId)
          : (await acceptContact(source.requestId)).snapshot;
        if (inboxStore.getState().accountId === accountId)
          canonicalStore.getState().acceptSnapshot(snapshot);
      } else if (source.type === "join") {
        await fetchScopedJoinRequests(scopedSpaceQueryStore, source.space);
        const fresh = scopedSpaceQueryStore.getState().entries[scopedJoinRequestsKey(source.space)];
        if (fresh?.kind !== "joinRequests" || fresh.status !== "ready")
          throw new Error("join_request_unavailable");
        if (
          !fresh.requests.some(
            (request) =>
              request.requesterAccountId === source.peer &&
              request.requestedAtMs === source.requestedAt,
          )
        ) {
          toast.show({ tone: "info", title: text.outcome("handled") });
          return;
        }
        if (negative) await scopedDenyJoinRequest(source.space, source.peer);
        else await scopedApproveJoinRequest(source.space, source.peer);
        recordInboxOutcome(item.id, negative ? "declined" : "accepted");
        await fetchScopedJoinRequests(scopedSpaceQueryStore, source.space);
        refreshScopedJoins();
      }
      toast.show({
        tone: "positive",
        title: negative
          ? text.outcome("declined")
          : source.type === "join"
            ? text.approved
            : text.outcome("accepted"),
      });
    } catch {
      toast.show({ tone: "danger", title: text.failed });
    } finally {
      if (alive.current) setBusy(null);
    }
  }
  return { busy, jump, act, passwordPrompt: password.prompt };
}
