import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";

import type { ScopedPoll } from "../../bridge/scopedMessageDto";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { Check } from "lucide-react";

import { scopedAuthor, type ScopedAuthorNaming } from "../scopedSpaces/scopedTimelineAdapter";
import { createVoteDebounce, type VoteDebounce } from "./voteDebounce";

/** One page of an option's voters, from a Space or a DM poll. */
export interface PollVotersPage {
  accountIds: string[];
  next: string | null;
}

export type PollVotersLoader = (
  option: number,
  cursor: string | null,
) => Promise<PollVotersPage>;

const VOTERS_PER_PAGE = 50;
const MULTIPLE_DEBOUNCE_MS = 2_000;

/** Whether a poll is closed now, by its early end or its scheduled end. */
export function pollEnded(poll: ScopedPoll, now: number): boolean {
  return poll.endedAtMs !== null || (poll.endsAtMs !== null && now > poll.endsAtMs);
}

/** The end preset nearest to `endsAtMs`, for the meta line. */
function endLabel(poll: ScopedPoll, text: ReturnType<typeof useI18n>["messages"]["scopedSpaces"]): string {
  if (poll.endedAtMs !== null) return text.pollEnded;
  if (poll.endsAtMs === null) return text.pollNoEnd;
  const left = poll.endsAtMs - Date.now();
  if (left <= 0) return text.pollEnded;
  const hour = 60 * 60 * 1000;
  if (left <= hour) return text.pollEndsIn(text.pollOneHour);
  if (left <= 24 * hour) return text.pollEndsIn(text.pollOneDay);
  if (left <= 3 * 24 * hour) return text.pollEndsIn(text.pollThreeDays);
  return text.pollEndsIn(text.pollOneWeek);
}

/**
 * Polls: one poll's card, above the reaction bar of the message that carries
 * it. Option rows are buttons while the reader may vote and plain list items
 * once the poll ends; the result bar and the count are text, never color
 * alone. The reader's own choice is optimistic, sent after a 2 s debounce
 * for a multiple-choice poll, and rolled back when `onVote` answers false.
 * A multiple-choice ballot with three choices is still one vote.
 */
export function PollCard({
  poll,
  naming,
  voters,
  onVote,
  onShowVoters,
  disabled = false,
}: {
  poll: ScopedPoll;
  naming: ScopedAuthorNaming;
  /** Fetched only when an option's count opens the voters panel. */
  voters?: PollVotersLoader;
  /** `true` once the vote is written; `false` rolls the optimistic choice back. */
  onVote(choices: number): Promise<boolean>;
  /** Called when the voters panel opens, for a host that records the click. */
  onShowVoters?(option: number): void;
  /** A locked chat or a deleted target: no interaction, counts stay. */
  disabled?: boolean;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.scopedSpaces;
  const [pending, setPending] = useState<number | null>(null);
  const send = useRef(onVote);
  const mounted = useRef(true);
  const debounce = useRef<VoteDebounce | null>(null);
  const ended = pollEnded(poll, Date.now());
  const active = poll.canVote && !ended && !disabled;
  const choices = pending ?? poll.myChoices;
  const deltaVoters = (choices === 0 ? 0 : 1) - (poll.myChoices === 0 ? 0 : 1);
  const number = useMemo(() => new Intl.NumberFormat(localeTag), [localeTag]);

  useEffect(() => {
    setPending(null);
  }, [poll.myChoices, poll.endedAtMs, poll.endsAtMs]);

  useEffect(() => {
    send.current = onVote;
  }, [onVote]);

  // A card that unmounts inside the debounce still sends its ballot.
  useEffect(() => {
    mounted.current = true;
    debounce.current = createVoteDebounce((next) => {
      void send.current(next).then((ok) => {
        if (!ok && mounted.current) setPending(null);
      });
    }, MULTIPLE_DEBOUNCE_MS);
    return () => {
      mounted.current = false;
      debounce.current?.dispose();
      debounce.current = null;
    };
  }, []);

  function choose(option: number) {
    if (!active) return;
    const bit = 1 << option;
    const next = poll.multiple
      ? choices ^ bit
      : choices & bit
        ? 0
        : bit;
    setPending(next);
    debounce.current?.schedule(next);
    if (!poll.multiple) debounce.current?.flush();
  }

  return (
    <section
      data-scope="poll"
      data-part="card"
      data-state={ended ? "ended" : "open"}
      data-show-voters={poll.showVoters ? "" : undefined}
      aria-label={poll.question}
      className="hub-has-scope hub-scope-poll hub-has-part hub-part-card"
    >
      <div data-scope="poll" data-part="head" className="hub-has-scope hub-scope-poll hub-has-part hub-part-head">
        <h3 data-scope="poll" data-part="question" className="hub-has-scope hub-scope-poll hub-has-part hub-part-question">
          {poll.question}
        </h3>
      </div>
      <ul data-scope="poll" data-part="options" className="hub-has-scope hub-scope-poll hub-has-part hub-part-options">
        {poll.options.map((option, index) => {
          const chosen = (choices & (1 << index)) !== 0;
          const count = Math.max(0, option.count + (chosen ? 1 : 0) - ((poll.myChoices & (1 << index)) !== 0 ? 1 : 0));
          const total = Math.max(poll.totalVotes + deltaVoters, 0);
          const percent = total === 0 ? 0 : Math.round((count / total) * 100);
          const label = text.pollOptionAria(option.text, count, percent);
          const row = (
            <>
              <span data-scope="poll" data-part="option-label" className="hub-has-scope hub-scope-poll hub-has-part hub-part-option-label">
                {option.text}
              </span>
              {chosen && (
                <Check
                  aria-hidden="true"
                  focusable={false}
                  data-scope="poll"
                  data-part="option-check"
                  className="hub-has-scope hub-scope-poll hub-has-part hub-part-option-check"
                />
              )}
              <span
                data-scope="poll"
                data-part="bar"
                data-chosen={chosen ? "" : undefined}
                aria-hidden="true"
                style={{ "--poll-share": String(percent / 100) } as CSSProperties}
                className="hub-has-scope hub-scope-poll hub-has-part hub-part-bar"
              >
                <span data-scope="poll" data-part="bar-fill" className="hub-has-scope hub-scope-poll hub-has-part hub-part-bar-fill" />
              </span>
            </>
          );
          return (
            <li
              key={`${index}-${option.text}`}
              data-scope="poll"
              data-part="option"
              data-chosen={chosen ? "" : undefined}
              className="hub-has-scope hub-scope-poll hub-has-part hub-part-option"
            >
              {active ? (
                <button
                  type="button"
                  aria-pressed={chosen}
                  aria-label={label}
                  onClick={() => choose(index)}
                  data-scope="poll"
                  data-part="option-button"
                  className="hub-has-scope hub-scope-poll hub-has-part hub-part-option-button"
                >
                  {row}
                </button>
              ) : (
                <div aria-label={label} data-scope="poll" data-part="option-static" className="hub-has-scope hub-scope-poll hub-has-part hub-part-option-static">
                  {row}
                </div>
              )}
              {poll.showVoters && voters !== undefined && count > 0 ? (
                <PollVoters
                  option={index}
                  count={count}
                  percent={percent}
                  load={voters}
                  naming={naming}
                  onOpen={onShowVoters}
                />
              ) : (
                <span
                  data-scope="poll"
                  data-part="option-count"
                  data-numeric=""
                  className="hub-has-scope hub-scope-poll hub-has-part hub-part-option-count"
                >
                  {number.format(count)}
                  <span data-type="meta"> · {number.format(percent)}%</span>
                </span>
              )}
            </li>
          );
        })}
      </ul>
      <p data-scope="poll" data-part="meta" data-type="meta" className="hub-has-scope hub-scope-poll hub-has-part hub-part-meta">
        <span>{poll.multiple ? text.pollMultipleChoice : text.pollSingleChoice}</span>
        <span aria-hidden="true"> · </span>
        <span>{endLabel(poll, text)}</span>
        <span aria-hidden="true"> · </span>
        <span>{text.pollVotes(poll.totalVotes + deltaVoters)}</span>
        {!poll.showVoters && (
          <>
            <span aria-hidden="true"> · </span>
            <span data-scope="poll" data-part="counts-only">{text.pollCountsOnly}</span>
          </>
        )}
      </p>
    </section>
  );
}

type VotersState =
  | { status: "closed" }
  | { status: "loading" }
  | { status: "ready"; names: string[]; count: number; next: string | null }
  | { status: "failed" };

const CLOSED: VotersState = { status: "closed" };

/** The voters of one option: fetched on open, paged 50 at a time. */
function PollVoters({
  option,
  count,
  percent,
  load,
  naming,
  onOpen,
}: {
  option: number;
  count: number;
  percent: number;
  load: PollVotersLoader;
  naming: ScopedAuthorNaming;
  onOpen?(option: number): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.scopedSpaces;
  const [state, setState] = useState<VotersState>(CLOSED);
  const open = state.status !== "closed";

  function fetchPage(cursor: string | null) {
    setState((before) =>
      before.status === "ready"
        ? before
        : { status: "loading" },
    );
    void load(option, cursor).then(
      (page) => {
        setState((before) => {
          const names = page.accountIds.map((accountId) => scopedAuthor(accountId, naming).name);
          const kept = before.status === "ready" ? before.names : [];
          const all = [...kept, ...names];
          return { status: "ready", names: all, count: all.length, next: page.next };
        });
      },
      () => setState({ status: "failed" }),
    );
  }

  function toggle() {
    if (open) {
      setState(CLOSED);
      return;
    }
    onOpen?.(option);
    fetchPage(null);
  }

  return (
    <div data-scope="poll" data-part="voters-wrap" className="hub-has-scope hub-scope-poll hub-has-part hub-part-voters-wrap">
      <button
        type="button"
        aria-expanded={open}
        aria-label={text.pollVoters}
        onClick={toggle}
        data-scope="poll"
        data-part="voters-toggle"
        data-numeric=""
        className="hub-has-scope hub-scope-poll hub-has-part hub-part-voters-toggle"
      >
        {new Intl.NumberFormat(localeTag).format(count)}
        <span data-type="meta"> · {percent}%</span>
      </button>
      {state.status !== "closed" && (
        <div
          role="region"
          aria-label={`${text.pollVoters}: ${text.pollOption}`}
          data-scope="poll"
          data-part="voters"
          className="hub-has-scope hub-scope-poll hub-has-part hub-part-voters"
        >
          {state.status === "loading" && <p data-type="meta">{text.pollVotersLoading}</p>}
          {state.status === "failed" && <p data-type="meta">{text.pollVotersFailed}</p>}
          {state.status === "ready" && state.names.length === 0 && (
            <p data-type="meta">{text.pollVotersEmpty}</p>
          )}
          {state.status === "ready" && state.names.length > 0 && (
            <ul data-scope="poll" data-part="voters-list" className="hub-has-scope hub-scope-poll hub-has-part hub-part-voters-list">
              {state.names.map((name, index) => (
                <li key={`${name}-${index}`} data-scope="poll" data-part="voter" data-mine={name === scopedAuthor(naming.localAccountId, naming).name ? "" : undefined}>
                  {name}
                </li>
              ))}
            </ul>
          )}
          {state.status === "ready" && state.next !== null && (
            <HubButton variant="quiet" size="sm" onClick={() => fetchPage(state.next)}>
              {text.pollLoadMore}
            </HubButton>
          )}
        </div>
      )}
    </div>
  );
}

/** Loads one page of a poll option's voters from a Space. */
export function spacePollVoters(
  spaceId: string,
  channelId: string,
  messageId: string,
): PollVotersLoader {
  return async (option, cursor) => {
    const { scopedPollVoters } = await import("../../bridge/scopedMessagesBridge");
    return scopedPollVoters(spaceId, channelId, messageId, option, cursor, VOTERS_PER_PAGE);
  };
}

/** Loads one page of a DM poll option's voters. */
export function directPollVoters(
  peerAccountId: string,
  deliveryId: string,
): PollVotersLoader {
  return async (option, _cursor) => {
    const { directPollVoters: load } = await import("../../bridge/backend");
    return load(peerAccountId, deliveryId, option, VOTERS_PER_PAGE);
  };
}
