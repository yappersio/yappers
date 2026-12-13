import { Fragment, memo, useEffect, useMemo, useRef } from "react";

import { scopedRequestMemberCards, SCOPED_MEMBER_CARDS_PER_REQUEST } from "../../bridge/scopedSpacesBridge";
import { useScopedAuthorMembers } from "./scopedAuthorMembers";
import { scopedMemberNames } from "./scopedTimelineAdapter";
import { BrandBird } from "../../shared/ui/brand/BrandBird";

import { useI18n } from "../../i18n/I18nProvider";

import {
  rememberTyperNames,
  shownTypers,
  typingSegments,
  type TypingSegment,
} from "./scopedTyping";
import { useScopedChannelTypers } from "./scopedTypingWatch";
import { useScopedNaming } from "./useScopedNaming";

/**
 * Who types in a Space channel, in the line above its composer (test round 1, T29d): "Mert is
 * typing...", "Mert and Deniz are typing..." or "Several people are typing...", drawn in each
 * look's own way (three hopping dots; Night Transit's shuttling light). It reads the typers the
 * backend reports (`scopedTypingWatch.ts`), leaves out this account and the accounts the reader
 * blocks, and names the rest as the channel's messages name their authors. Nobody typing is an
 * empty line that keeps its room (or, where the look keeps none, takes none). Memoized: the
 * composer around it renders on every keystroke.
 */
export const ScopedTypingLine = memo(function ScopedTypingLine({
  spaceId,
  channelId,
  thread,
}: {
  spaceId: string;
  channelId: string;
  /** The thread (its anchor) whose typers this line names; the channel's own without it. */
  thread?: string;
}) {
  const { messages } = useI18n();
  const words = messages.presence.typing;
  const naming = useScopedNaming(spaceId);
  const accountIds = useScopedChannelTypers(spaceId, channelId, thread);
  // A typer need not be a friend, a recent author or on the visible roster page.
  const unknown = useMemo(() => shownTypers(accountIds, naming)
    .filter((typer) => !typer.known).map((typer) => typer.accountId), [accountIds, naming]);
  const rows = useScopedAuthorMembers(naming.localAccountId, spaceId, null, unknown);
  const wanted = unknown.join("\n");
  useEffect(() => {
    if (!wanted) return;
    const ids = wanted.split("\n");
    for (let i = 0; i < ids.length; i += SCOPED_MEMBER_CARDS_PER_REQUEST) {
      void scopedRequestMemberCards(spaceId, ids.slice(i, i + SCOPED_MEMBER_CARDS_PER_REQUEST)).catch(() => undefined);
    }
  }, [spaceId, wanted]);
  const remembered = useRef(new Map<string, string>());
  const segments = useMemo(() => {
    const memberNames = new Map([...scopedMemberNames(rows ?? []), ...naming.memberNames]);
    const typers = rememberTyperNames(shownTypers(accountIds, { ...naming, memberNames }), remembered.current);
    return typingSegments(typers, words);
  }, [accountIds, naming, rows, words]);
  return <ScopedTypingLineView segments={segments} />;
});

/**
 * The line for one sentence, or none (`null`). A sentence that goes fades out with its words
 * still in place, hidden from assistive technology at once; the line is a polite live region, so
 * a screen reader hears each new sentence once.
 */
export function ScopedTypingLineView({ segments }: { segments: readonly TypingSegment[] | null }) {
  const last = useRef<readonly TypingSegment[] | null>(null);
  if (segments !== null) last.current = segments;
  const shown = segments ?? last.current;
  const on = segments !== null;
  return (
    <div data-scope="typing-line" data-part="root" data-state={on ? "on" : "off"} role="status"
      className="hub-has-scope hub-scope-typing-line hub-has-part hub-part-root"
    >
      {shown !== null && (
        <span data-scope="typing-line" data-part="who" aria-hidden={on ? undefined : true}
          className="hub-has-scope hub-scope-typing-line hub-has-part hub-part-who"
        >
          <span data-scope="typing-line" data-part="indicator" aria-hidden="true"
            className="hub-has-scope hub-scope-typing-line hub-has-part hub-part-indicator"
          >
            <BrandBird size={16} mode="typing" typing={on} />
          </span>
          <span data-scope="typing-line" data-part="text"
            className="hub-has-scope hub-scope-typing-line hub-has-part hub-part-text"
          >
            {shown.map((segment, index) =>
              segment.name ? (
                <b key={index}>{segment.text}</b>
              ) : (
                <Fragment key={index}>{segment.text}</Fragment>
              ),
            )}
          </span>
        </span>
      )}
    </div>
  );
}
