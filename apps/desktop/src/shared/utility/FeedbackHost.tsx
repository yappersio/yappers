import { AlertIcon, CloseIcon, SuccessIcon } from "../ui/icons/HubIcons";
import { useEffect, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import {
  feedbackOwnerKey,
  feedbackSemanticKey,
  type FeedbackNotice,
} from "../../features/feedback/feedbackModel";
import { useFeedbackStore } from "../../state/utility/feedbackStore";
import { useSnapshotCoordinator } from "../../app/bootstrap/SnapshotOwner";
import { HubButton } from "../ui/primitive/HubButton";

export function FeedbackHost() {
  const { messages } = useI18n();
  const notices = useFeedbackStore((state) => state.notices);
  const order = useFeedbackStore((state) => state.order);
  const announcement = useFeedbackStore((state) => state.announcement);
  const dismiss = useFeedbackStore((state) => state.dismiss);
  const pruneExpired = useFeedbackStore((state) => state.pruneExpired);
  const expiresAt = useFeedbackStore((state) => state.expiresAt);
  const coordinator = useSnapshotCoordinator();
  const [retryingOwner, setRetryingOwner] = useState<string | null>(null);
  const accountId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : null,
  );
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
    if (
      notice.retry?.kind !== "refresh-snapshot" ||
      retryingOwner !== null
    ) {
      return;
    }
    const key = feedbackOwnerKey(notice.owner);
    setRetryingOwner(key);
    try {
      await coordinator.refresh();
      dismiss(notice);
    } catch {
      // Keep the original typed notice available for another explicit retry.
    } finally {
      setRetryingOwner(null);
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
      </div>
      {visibleNotices.map((notice) => (
        <article
          key={feedbackSemanticKey(notice)}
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
              busy={retryingOwner === feedbackOwnerKey(notice.owner)}
              disabled={retryingOwner !== null}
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
      ))}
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
      return messages.deviceRevokeCommittedDegraded;
    case "open-intent-rejected":
      return messages.openIntentRejected;
  }
}
