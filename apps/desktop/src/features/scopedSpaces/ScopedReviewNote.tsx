// The note a held message wears in the timeline (test round 1, T34b). The word filter holds a message
// for review; only its author and members who hold `moderate_messages` are shown it, so the reader is
// one of the two: the author reads "Waiting for review", the time left, and which words held it; a
// moderator reads the same plus Approve and Delete. Approve asks the backend to show that revision to
// everyone and re-reads the channel's page, so the note goes with it; a revision that waits no more
// (edited, deleted or approved elsewhere) says so instead of failing. Delete is the row's own delete,
// which asks first.

import { Clock } from "lucide-react";
import { useEffect, useState } from "react";
import { useStore } from "zustand";

import type { ScopedMessage, ScopedMessageReview } from "../../bridge/scopedMessageDto";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { scopedSpaceCapabilities } from "./scopedSpaceCapabilities";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, type ScopedSpaceQueryState } from "./scopedSpaceQueryStore";
import { approvalNotice, approveHeldMessageAction } from "./scopedWordFilterActions";
import { entriesText, reviewLabels, timeLeft } from "./wordFilterModel";

/** How often the time left is recomputed. */
const TICK_MS = 30_000;

/**
 * Whether the local account holds `moderate_messages` in the Space (pure): from the Space list the
 * store holds for that account, and false while it does not hold one.
 */
export function scopedCanModerate(
  state: Pick<ScopedSpaceQueryState, "accountId" | "entries">,
  accountId: string,
  spaceId: string,
): boolean {
  if (state.accountId !== accountId) return false;
  const entry = state.entries[SCOPED_SPACE_LIST_KEY];
  if (entry?.kind !== "spaceList") return false;
  const space = entry.spaces.find((candidate) => candidate.spaceId === spaceId);
  return space !== undefined && scopedSpaceCapabilities(space).moderateMessages;
}

export interface ReviewNoteViewProps {
  review: ScopedMessageReview;
  now: number;
  /** The reader wrote the message. */
  own: boolean;
  /** The reader holds `moderate_messages`: Approve is theirs. */
  canModerate: boolean;
  /** The reader may delete the message (their own, or `delete_others_messages`). */
  canDelete: boolean;
  approving: boolean;
  onApprove(): void;
  onDelete(): void;
}

export function ScopedReviewNoteView({
  review,
  now,
  own,
  canModerate,
  canDelete,
  approving,
  onApprove,
  onDelete,
}: ReviewNoteViewProps) {
  const { messages } = useI18n();
  const text = messages.wordFilter.note;
  const sectionText = messages.wordFilter.section;
  const left = timeLeft(review.expiresAtMs, now);
  return (
    <div data-scope="review-note" data-part="root" data-role={own ? "author" : "moderator"} className="hub-has-scope hub-scope-review-note hub-has-part hub-part-root">
      <p data-scope="review-note" data-part="title" data-type="meta" className="hub-has-scope hub-scope-review-note hub-has-part hub-part-title">
        <Clock aria-hidden="true" size={12} data-scope="review-note" data-part="icon" className="hub-has-scope hub-scope-review-note hub-has-part hub-part-icon" />
        <span>{text.waiting}</span>
        <span data-scope="review-note" data-part="left" data-numeric="" className="hub-has-scope hub-scope-review-note hub-has-part hub-part-left">
          {sectionText.timeLeft(left.unit, left.count)}
        </span>
      </p>
      <p data-scope="review-note" data-part="detail" data-type="caption" className="hub-has-scope hub-scope-review-note hub-has-part hub-part-detail">
        {own ? text.forAuthor : text.forModerator}
      </p>
      <p data-scope="review-note" data-part="matched" data-type="caption" className="hub-has-scope hub-scope-review-note hub-has-part hub-part-matched">
        {text.matched(
          entriesText(reviewLabels(review.entries, review.reasons, sectionText.reasons)),
        )}
      </p>
      {canModerate && (
        <div data-scope="review-note" data-part="actions" className="hub-has-scope hub-scope-review-note hub-has-part hub-part-actions">
          <HubButton
            type="button"
            variant="primary"
            size="xs"
            state={Boolean(approving) ? "busy" : "idle"}
            disabled={approving}
            onClick={onApprove}
          >
            {text.approve}
          </HubButton>
          {canDelete && (
            <HubButton
              type="button"
              variant="secondary"
              size="xs"
              disabled={approving}
              onClick={onDelete}
            >
              {text.deleteHeld}
            </HubButton>
          )}
        </div>
      )}
    </div>
  );
}

/**
 * The note on a held message of the real timeline. `onDelete` is the row's own delete, which asks
 * through the shared confirm; the note offers it to whoever may delete the message.
 */
export function ScopedReviewNote({
  spaceId,
  channelId,
  message,
  review,
  localAccountId,
  canDeleteOthers,
  onDelete,
}: {
  spaceId: string;
  channelId: string;
  message: ScopedMessage;
  review: ScopedMessageReview;
  localAccountId: string;
  canDeleteOthers: boolean;
  onDelete(): void;
}) {
  const { messages } = useI18n();
  const errors = messages.scopedSpaces;
  const canModerate = useStore(scopedSpaceQueryStore, (state) =>
    scopedCanModerate(state, localAccountId, spaceId),
  );
  const [now, setNow] = useState(() => Date.now());
  const [approving, setApproving] = useState(false);
  const own = message.authorAccountId === localAccountId;

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), TICK_MS);
    return () => window.clearInterval(timer);
  }, []);

  async function approve() {
    if (approving) return;
    setApproving(true);
    const result = await approveHeldMessageAction(
      scopedSpaceQueryStore,
      spaceId,
      channelId,
      message.createOperationId,
      review.revisionOperationId,
    );
    setApproving(false);
    toast.show(
      approvalNotice(
        result,
        message.createOperationId,
        messages.wordFilter.section,
        errors,
        () => void approve(),
      ),
    );
  }

  return (
    <ScopedReviewNoteView
      review={review}
      now={now}
      own={own}
      canModerate={canModerate}
      canDelete={own || canDeleteOthers}
      approving={approving}
      onApprove={() => void approve()}
      onDelete={onDelete}
    />
  );
}
