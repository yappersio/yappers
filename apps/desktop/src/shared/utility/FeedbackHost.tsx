import { AlertIcon, CloseIcon, SuccessIcon } from "../ui/icons/HubIcons";

import { useI18n } from "../../i18n/I18nProvider";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import {
  feedbackOwnerKey,
  type FeedbackNotice,
} from "../../features/feedback/feedbackModel";
import { useFeedbackStore } from "../../state/utility/feedbackStore";

export function FeedbackHost() {
  const { messages } = useI18n();
  const notices = useFeedbackStore((state) => state.notices);
  const order = useFeedbackStore((state) => state.order);
  const announcement = useFeedbackStore((state) => state.announcement);
  const dismiss = useFeedbackStore((state) => state.dismiss);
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
      >
        {visibleAnnouncement}
      </div>
      {visibleNotices.map((notice) => (
        <article
          key={feedbackOwnerKey(notice.owner)}
          className={`feedback-ribbon feedback-${notice.tone}`}
          data-feedback-owner={feedbackOwnerKey(notice.owner)}
          role={notice.tone === "danger" ? "alert" : "status"}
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
          <button
            type="button"
            className="icon-button"
            onClick={() => dismiss(notice.owner)}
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
