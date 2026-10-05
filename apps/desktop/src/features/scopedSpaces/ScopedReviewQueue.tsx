// The review queue of Space settings > Moderation (test round 1, T34b): the messages the Space's word
// filter holds, newest first (the backend lists at most 200), each with the channel it waits in, its
// author, its text as this device shows it, the entries that matched and how long it still waits, and
// Approve and Delete. Delete asks first through the shared confirm. An empty queue says so.
//
// The queue is read through the bridge when the section opens and again whenever the Space says it
// changed (an approval elsewhere, an edit, a new held message); a row whose time ran out leaves on
// the minute's tick. Each row takes one action at a time, and an approval of a revision that waits no
// more -- edited, deleted, approved or gone meanwhile -- says so and re-reads instead of failing.

import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

import { scopedHeldMessages, type ScopedHeldMessage } from "../../bridge/scopedWordFilterBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { userTextLang } from "../../shared/theme/userTextLang";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { createReviewQueue, type QueueState } from "./reviewQueueController";
import { deleteScopedMessageAction } from "./scopedSpaceActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { approveHeldMessageAction, HELD_GONE_CODE } from "./scopedWordFilterActions";
import { useSpaceInvalidation } from "./useSpaceInvalidation";
import { canDeleteHeld, entriesText, timeLeft } from "./wordFilterModel";

/** The backend lists at most this many held messages (`MAX_SCOPED_HELD_MESSAGES`). */
const QUEUE_LIMIT = 200;
/** How often the time left is recomputed, and rows whose time ran out leave. */
const TICK_MS = 30_000;

export interface QueueRow {
  /** The held message's create operation id, its stable key. */
  key: string;
  channelLabel: string;
  authorName: string;
  authorId: string;
  /** The text as this device shows it; `null` while it cannot be read. */
  body: string | null;
  createdAtMs: number;
  entries: readonly string[];
  expiresAtMs: number;
  canDelete: boolean;
  busy: "approving" | "deleting" | null;
}

export interface QueueRowsContext {
  /** The local account, whose own held messages it may delete. */
  accountId: string;
  /** Channel names by id, from the Space's channel list. */
  channelNames: ReadonlyMap<string, string>;
  /** The name the timeline shows for an author. */
  nameOf(accountId: string): string;
  /** The reader holds `delete_others_messages`: Delete on other people's held messages too. */
  canDeleteOthers: boolean;
  text: Pick<MessageCatalog["wordFilter"]["section"], "queueChannel" | "queueUnknownChannel">;
}

/** The rows for what the backend holds and what the controller has out per row (pure). */
export function queueRows(
  held: readonly ScopedHeldMessage[],
  busy: QueueState["busy"],
  context: QueueRowsContext,
): QueueRow[] {
  return held.map(({ channelId, message }) => ({
    key: message.createOperationId,
    channelLabel: context.channelNames.has(channelId)
      ? context.text.queueChannel(context.channelNames.get(channelId) ?? "")
      : context.text.queueUnknownChannel,
    authorId: message.authorAccountId,
    authorName: context.nameOf(message.authorAccountId),
    body: message.content.kind === "available" ? message.content.text : null,
    createdAtMs: message.createdAtMs,
    entries: message.review?.entries ?? [],
    expiresAtMs: message.review?.expiresAtMs ?? 0,
    canDelete: canDeleteHeld(message.authorAccountId, context.accountId, context.canDeleteOthers),
    busy: busy[message.createOperationId] ?? null,
  }));
}

export interface ReviewQueueViewProps {
  phase: "loading" | "ready" | "error";
  errorCode: string | null;
  rows: readonly QueueRow[];
  /** The queue holds as many as the backend lists: there may be more. */
  truncated: boolean;
  now: number;
  onApprove(key: string): void;
  onDelete(key: string): void;
  onRefresh(): void;
}

/** A row whose time has not run out at `now`. */
function waiting(row: QueueRow, now: number): boolean {
  return row.expiresAtMs > now;
}

export function ScopedReviewQueueView({
  phase,
  errorCode,
  rows,
  truncated,
  now,
  onApprove,
  onDelete,
  onRefresh,
}: ReviewQueueViewProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.wordFilter.section;
  const errors = messages.scopedSpaces;
  const shown = rows.filter((row) => waiting(row, now));
  const time = new Intl.DateTimeFormat(localeTag, { dateStyle: "medium", timeStyle: "short" });

  return (
    <div data-scope="review-queue" data-part="root"
      className="hub-empty-body hub-has-scope hub-scope-review-queue hub-has-part hub-part-root"
    >
      <div data-scope="review-queue" data-part="head"
        className="hub-has-scope hub-scope-review-queue hub-has-part hub-part-head"
      >
        <h5 data-scope="word-filter" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-group-title"
        >
          {text.queueTitle}
          {phase === "ready" && shown.length > 0 && (
            <span data-scope="review-queue" data-part="count" data-numeric=""
              className="hub-has-scope hub-scope-review-queue hub-has-part hub-part-count"
            >
              {text.queueCount(shown.length)}
            </span>
          )}
        </h5>
        <HubButton type="button" variant="ghost" size="sm" onClick={onRefresh}>
          {text.queueRefresh}
        </HubButton>
      </div>
      <p data-scope="word-filter" data-part="lead" data-type="caption"
        className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-lead"
      >
        {text.queueLead}
      </p>

      {phase === "loading" && (
        <div data-scope="review-queue" data-part="loading" role="status" aria-label={text.queueLoading}
          className="hub-has-scope hub-scope-review-queue hub-has-part hub-part-loading"
        >
          <HubSkeleton shape="line" width="long" />
          <HubSkeleton shape="line" width="medium" />
        </div>
      )}
      {phase === "error" && (
        <HubEmptyState
          kind="error"
          title={text.queueFailedTitle}
          description={errors.errorMessage(errorCode)}
          actions={
            <HubButton type="button" variant="secondary" size="sm" onClick={onRefresh}>
              {errors.retry}
            </HubButton>
          }
        />
      )}
      {phase === "ready" && shown.length === 0 && <HubEmptyState description={text.queueEmpty} />}
      {phase === "ready" && shown.length > 0 && (
        <ul data-scope="review-queue" data-part="list"
          className="hub-has-scope hub-scope-review-queue hub-has-part hub-part-list"
        >
          {shown.map((row) => {
            const left = timeLeft(row.expiresAtMs, now);
            return (
              <li
                key={row.key}
                data-scope="review-queue"
                data-part="row"
                data-busy={row.busy ?? undefined}
                className="hub-has-scope hub-scope-review-queue hub-has-part hub-part-row"
              >
                <HubAvatar seed={row.authorId} name={row.authorName} size="md" standalone={false} />
                <div data-scope="review-queue" data-part="text"
                  className="hub-has-scope hub-scope-review-queue hub-has-part hub-part-text"
                >
                  <p data-scope="review-queue" data-part="meta" data-type="caption"
                    className="hub-has-scope hub-scope-review-queue hub-has-part hub-part-meta"
                  >
                    <b lang={userTextLang(row.authorName)}>{row.authorName}</b>
                    <span>{row.channelLabel}</span>
                    <time dateTime={new Date(row.createdAtMs).toISOString()} data-numeric="">
                      {time.format(row.createdAtMs)}
                    </time>
                  </p>
                  <p
                    data-scope="review-queue"
                    data-part="body"
                    data-type="body"
                    data-selectable=""
                    dir="auto"
                    className="hub-has-scope hub-scope-review-queue hub-has-part hub-part-body"
                  >
                    {row.body ?? text.queueNotReadable}
                  </p>
                  <p data-scope="review-queue" data-part="matched" data-type="caption"
                    className="hub-has-scope hub-scope-review-queue hub-has-part hub-part-matched"
                  >
                    {text.queueMatched(entriesText(row.entries))}
                  </p>
                  <p data-scope="review-queue" data-part="left" data-type="caption" data-numeric=""
                    className="hub-has-scope hub-scope-review-queue hub-has-part hub-part-left"
                  >
                    {text.timeLeft(left.unit, left.count)}
                  </p>
                </div>
                <div data-scope="review-queue" data-part="actions"
                  className="hub-has-scope hub-scope-review-queue hub-has-part hub-part-actions"
                >
                  <HubButton
                    type="button"
                    variant="primary"
                    size="sm"
                    busy={row.busy === "approving"}
                    disabled={row.busy !== null}
                    aria-label={text.approveLabel(row.authorName)}
                    onClick={() => onApprove(row.key)}
                  >
                    {text.approve}
                  </HubButton>
                  {row.canDelete && (
                    <HubButton
                      type="button"
                      variant="secondary"
                      size="sm"
                      busy={row.busy === "deleting"}
                      disabled={row.busy !== null}
                      aria-label={text.deleteLabel(row.authorName)}
                      onClick={() => onDelete(row.key)}
                    >
                      {text.deleteHeld}
                    </HubButton>
                  )}
                </div>
              </li>
            );
          })}
        </ul>
      )}
      {phase === "ready" && truncated && (
        <p data-scope="word-filter" data-part="lead" data-type="caption"
          className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-lead"
        >
          {text.queueTruncated}
        </p>
      )}
    </div>
  );
}

export interface ReviewQueueProps {
  spaceId: string;
  /** The local account, whose own held messages it may delete. */
  accountId: string;
  /** Channel names by id, from the Space's channel list. */
  channelNames: ReadonlyMap<string, string>;
  /** The name the timeline shows for an author. */
  nameOf(accountId: string): string;
  /** The reader holds `delete_others_messages`: Delete on other people's held messages too. */
  canDeleteOthers: boolean;
}

/** The queue on a Space: reads it, follows its changes, approves or deletes what a moderator picks. */
export function ScopedReviewQueue({
  spaceId,
  accountId,
  channelNames,
  nameOf,
  canDeleteOthers,
}: ReviewQueueProps) {
  const { messages } = useI18n();
  const text = messages.wordFilter.section;
  const confirm = useConfirm();
  // The controller reads its words when it speaks, so a language change reaches it without a new one.
  const words = useRef({ section: text, errors: messages.scopedSpaces });
  words.current = { section: text, errors: messages.scopedSpaces };
  const queue = useMemo(
    () =>
      createReviewQueue({
        list: () => scopedHeldMessages(spaceId),
        approve: (held) =>
          held.message.review == null
            ? Promise.resolve({ ok: false, errorCode: HELD_GONE_CODE })
            : approveHeldMessageAction(
                scopedSpaceQueryStore,
                spaceId,
                held.channelId,
                held.message.createOperationId,
                held.message.review.revisionOperationId,
              ),
        remove: (held) =>
          deleteScopedMessageAction(
            scopedSpaceQueryStore,
            spaceId,
            held.channelId,
            held.message.createOperationId,
          ),
        confirm,
        notify: (options) => void toast.show(options),
        text: () => words.current,
      }),
    [confirm, spaceId],
  );
  const state = useSyncExternalStore(queue.subscribe, queue.getState, queue.getState);
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    void queue.start();
    return () => queue.stop();
  }, [queue]);
  useSpaceInvalidation(spaceId, () => void queue.read());

  // The time left, and rows whose time ran out.
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), TICK_MS);
    return () => window.clearInterval(timer);
  }, []);

  const rows = queueRows(state.held, state.busy, {
    accountId,
    channelNames,
    nameOf,
    canDeleteOthers,
    text,
  });

  return (
    <ScopedReviewQueueView
      phase={state.phase}
      errorCode={state.errorCode}
      rows={rows}
      truncated={state.held.length >= QUEUE_LIMIT}
      now={now}
      onApprove={(key) => void queue.approve(key)}
      onDelete={(key) => void queue.remove(key)}
      onRefresh={() => void (state.phase === "error" ? queue.restart() : queue.read())}
    />
  );
}
