import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import {
  canonicalStore,
  useCanonicalStore,
} from "../../state/canonical/canonicalStore";
import {
  feedbackOwnerKey,
  feedbackSemanticKey,
  type FeedbackNotice,
  type FeedbackSemanticKey,
  type FeedbackTone,
} from "../../features/feedback/feedbackModel";
import { canonicalFeedbackResolved } from "../../features/feedback/feedbackResolution";
import {
  feedbackStore,
  useFeedbackStore,
} from "../../state/utility/feedbackStore";
import { useSnapshotCoordinator } from "../../app/bootstrap/SnapshotOwner";
import { toast, type ToastId, type ToastOptions, type ToastTone } from "../ui/overlay/toast";
import { announceMessage } from "../ui/primitive/liveAnnouncer";

const TOAST_TONE: Record<FeedbackTone, ToastTone> = {
  success: "positive",
  degraded: "warning",
  danger: "danger",
};

/**
 * The renderer of `feedbackStore` notices (design-system 7.6): every visible
 * notice is one toast (a persistent notice, one that needs an explicit
 * resolution, stays until it is resolved; a transient one closes after two
 * seconds like every toast), deduped by its semantic key; closing the toast
 * dismisses the notice, and a notice that leaves the store takes its toast
 * with it. The store's polite announcement goes to the app's live region.
 */
export function FeedbackHost() {
  const { messages } = useI18n();
  const notices = useFeedbackStore((state) => state.notices);
  const order = useFeedbackStore((state) => state.order);
  const announcement = useFeedbackStore((state) => state.announcement);
  const dismiss = useFeedbackStore((state) => state.dismiss);
  const resolveIfGeneration = useFeedbackStore(
    (state) => state.resolveIfGeneration,
  );
  const pruneExpired = useFeedbackStore((state) => state.pruneExpired);
  const expiresAt = useFeedbackStore((state) => state.expiresAt);
  const coordinator = useSnapshotCoordinator();
  const retryingKeysRef = useRef(new Set<FeedbackSemanticKey>());
  const aliveRef = useRef(true);
  const [retryingKeys, setRetryingKeys] = useState<
    ReadonlySet<FeedbackSemanticKey>
  >(() => new Set());
  const snapshot = useCanonicalStore((state) =>
    state.loadState.kind === "ready"
      ? state.loadState.snapshot
      : null,
  );
  const accountId =
    snapshot?.account.state === "ready"
      ? snapshot.account.accountId
      : null;
  const visibleNotices = order
    .map((key) => notices[key])
    .filter(
      (notice): notice is FeedbackNotice =>
        notice !== undefined && notice.owner.accountId === accountId,
    );
  const visibleAnnouncement =
    announcement?.owner.accountId === accountId
      ? announcement.text
      : null;

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      retryingKeysRef.current.clear();
    };
  }, []);

  useEffect(() => {
    if (snapshot === null) return;
    for (const notice of Object.values(notices)) {
      if (canonicalFeedbackResolved(notice, snapshot)) {
        resolveIfGeneration(
          feedbackSemanticKey(notice),
          notice.owner.generation,
        );
      }
    }
  }, [notices, resolveIfGeneration, snapshot]);

  useEffect(() => {
    const nextExpiry = [
      ...Object.values(expiresAt),
      ...(announcement === null ? [] : [announcement.expiresAt]),
    ].reduce<number | null>(
      (earliest, expiry) =>
        earliest === null || expiry < earliest ? expiry : earliest,
      null,
    );
    if (nextExpiry === null) return;
    const timer = window.setTimeout(
      () => pruneExpired(),
      Math.max(0, nextExpiry - Date.now()),
    );
    return () => window.clearTimeout(timer);
  }, [announcement, expiresAt, pruneExpired]);

  async function retry(notice: FeedbackNotice) {
    if (notice.retry?.kind !== "refresh-snapshot") {
      return;
    }
    const key = feedbackSemanticKey(notice);
    if (retryingKeysRef.current.has(key)) return;
    retryingKeysRef.current.add(key);
    setRetryingKeys(new Set(retryingKeysRef.current));
    const startingRevision = canonicalStore.getState().revision;
    try {
      await coordinator.refresh();
      if (!aliveRef.current) return;
      const canonical = canonicalStore.getState();
      if (
        canonical.revision <= startingRevision ||
        canonical.loadState.kind !== "ready" ||
        canonical.loadState.snapshot.account.state !== "ready" ||
        canonical.loadState.snapshot.account.accountId !==
          notice.owner.accountId ||
        feedbackStore.getState().notices[key] !== notice ||
        !canonicalFeedbackResolved(
          notice,
          canonical.loadState.snapshot,
        )
      ) {
        return;
      }
      feedbackStore
        .getState()
        .resolveIfGeneration(key, notice.owner.generation);
    } catch {
      // Keep the original typed notice available for another explicit retry.
    } finally {
      retryingKeysRef.current.delete(key);
      if (aliveRef.current) {
        setRetryingKeys(new Set(retryingKeysRef.current));
      }
    }
  }

  const toasts = useRef(new Map<FeedbackSemanticKey, ToastId>());
  const optionsFor = (notice: FeedbackNotice): ToastOptions => {
    const semanticKey = feedbackSemanticKey(notice);
    const retrying = retryingKeys.has(semanticKey);
    return {
      tone: retrying ? "progress" : TOAST_TONE[notice.tone],
      title: noticeMessage(notice, messages.feedback),
      action:
        notice.retry?.kind === "refresh-snapshot" && !retrying
          ? { label: messages.common.retry, onAction: () => void retry(notice) }
          : undefined,
      duration: notice.policy.durability === "persistent" ? "persistent" : undefined,
      dedupeKey: semanticKey,
      owner: feedbackOwnerKey(notice.owner),
      onDismiss: () => dismiss(notice),
    };
  };

  // Notices in, toasts out: show new ones, update changed ones, dismiss gone ones.
  useEffect(() => {
    const live = new Set<FeedbackSemanticKey>();
    for (const notice of visibleNotices) {
      const key = feedbackSemanticKey(notice);
      live.add(key);
      const existing = toasts.current.get(key);
      if (existing === undefined) toasts.current.set(key, toast.show(optionsFor(notice)));
      else toast.update(existing, optionsFor(notice));
    }
    for (const [key, id] of toasts.current) {
      if (live.has(key)) continue;
      toasts.current.delete(key);
      toast.dismiss(id);
    }
  });

  useEffect(
    () => () => {
      for (const id of toasts.current.values()) toast.dismiss(id);
      toasts.current.clear();
    },
    [],
  );

  // The store's announcement goes to the app's one live region.
  useEffect(() => {
    if (visibleAnnouncement === null || announcement === null) return;
    announceMessage(visibleAnnouncement, { dedupeKey: `feedback-${announcement.id}` });
  }, [announcement, visibleAnnouncement]);

  return null;
}

function noticeMessage(
  notice: FeedbackNotice,
  messages: {
    profileRefreshPending: string;
    deviceRefreshDegraded: string;
    deviceRevokeCommittedDegraded: string;
    openIntentRejected: string;
  },
): string {
  switch (notice.message) {
    case "profile-refresh-pending":
      return messages.profileRefreshPending;
    case "device-refresh-degraded":
      return messages.deviceRefreshDegraded;
    case "device-revoke-committed-degraded":
    case "device-network-refresh-degraded":
      return messages.deviceRevokeCommittedDegraded;
    case "open-intent-rejected":
      return messages.openIntentRejected;
  }
}
