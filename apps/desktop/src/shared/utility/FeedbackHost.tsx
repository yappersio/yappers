import { AlertIcon, CloseIcon, SuccessIcon } from "../ui/icons/HubIcons";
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
} from "../../features/feedback/feedbackModel";
import { canonicalFeedbackResolved } from "../../features/feedback/feedbackResolution";
import {
  feedbackStore,
  useFeedbackStore,
} from "../../state/utility/feedbackStore";
import { useSnapshotCoordinator } from "../../app/bootstrap/SnapshotOwner";
import { HubButton } from "../ui/primitive/HubButton";
import {
  RelayStatusToast,
  type RelayAnnouncement,
} from "../../app/shell/RelayStatusToast";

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
  const [relayAnnouncement, setRelayAnnouncement] =
    useState<RelayAnnouncement | null>(null);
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

  return (
    <div
      id="feedback-host"
      className="feedback-host"
    >
      <div
        className="hub-visually-hidden"
        role="status"
        aria-live="polite"
        aria-atomic="true"
        data-announcement-id={announcement?.id}
      >
        {visibleAnnouncement === null ? null : (
          <span key={announcement?.id}>{visibleAnnouncement}</span>
        )}
        {relayAnnouncement === null ? null : (
          <span key={`relay-${relayAnnouncement.id}`}>
            {relayAnnouncement.text}
          </span>
        )}
      </div>
      {/* Plan slice N1: the relay notices take the column's top row, so the
          ribbons below never move and nothing overlaps; this host's one
          live region above announces them. */}
      <RelayStatusToast onAnnounce={setRelayAnnouncement} />
      {visibleNotices.map((notice) => {
        const semanticKey = feedbackSemanticKey(notice);
        const retrying = retryingKeys.has(semanticKey);
        return (
          <article
            key={semanticKey}
            className={`feedback-ribbon feedback-${notice.tone}`}
            data-feedback-owner={feedbackOwnerKey(notice.owner)}
            data-feedback-placement={notice.placement}
          >
            {notice.tone === "success" ? (
              <SuccessIcon aria-hidden="true" size={18} />
            ) : (
              <AlertIcon aria-hidden="true" size={18} />
            )}
            <div>
              <strong>{noticeMessage(notice, messages.feedback)}</strong>
              {notice.code !== null && (
                <code>{messages.feedback.diagnosticCode(notice.code)}</code>
              )}
            </div>
            {notice.retry?.kind === "refresh-snapshot" && (
              <HubButton
                type="button"
                variant="quiet"
                size="compact"
                busy={retrying}
                disabled={retrying}
                onClick={() => void retry(notice)}
              >
                {messages.common.retry}
              </HubButton>
            )}
            <button
              type="button"
              className="icon-button"
              onClick={() => dismiss(notice)}
              aria-label={messages.feedback.close}
            >
              <CloseIcon aria-hidden="true" size={16} />
            </button>
          </article>
        );
      })}
    </div>
  );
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
