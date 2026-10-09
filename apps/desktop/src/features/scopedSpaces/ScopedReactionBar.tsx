import { useEffect, useState } from "react";

import type { ScopedReaction } from "../../bridge/scopedMessageDto";
import { scopedMessageReactors } from "../../bridge/scopedMessagesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { EmojiGlyph } from "../../shared/ui/EmojiGlyph";

import { ScopedReactionPicker } from "./ScopedReactionPicker";
import { reactorNames, SCOPED_REACTORS_SHOWN } from "./scopedReactionModel";
import { scopedAuthor, type ScopedAuthorNaming } from "./scopedTimelineAdapter";

export interface ScopedReactionTarget {
  spaceId: string;
  channelId: string;
  messageId: string;
}

/**
 * A message's reaction chips (design-system 10.2, the concepts' `.reacts`):
 * each chip its emoji and count, the reader's own highlighted and pressed
 * (`aria-pressed`); pressing a chip toggles the reader's reaction with it,
 * and the add chip at the end opens the picker. Without `add_reactions`
 * (`onToggle` null) the chips only show who reacted. Hovering or focusing a
 * chip names who reacted, read from the backend when the tooltip opens.
 * Nothing renders for a message without reactions.
 */
export function ScopedReactionBar({
  target,
  reactions,
  naming,
  onToggle,
  onPickerOpenChange,
  localReactorsSummary,
}: {
  target?: ScopedReactionTarget;
  reactions: readonly ScopedReaction[];
  naming: ScopedAuthorNaming;
  onToggle: ((emoji: string, present: boolean) => void) | null;
  onPickerOpenChange(open: boolean): void;
  /** DM participant projection; default Space callers keep their fetch path. */
  localReactorsSummary?(reaction: ScopedReaction): readonly string[];
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  if (reactions.length === 0) return null;
  return (
    <div role="group" aria-label={text.reactionsLabel} data-scope="reaction" data-part="bar"
      className="hub-has-scope hub-scope-reaction hub-has-part hub-part-bar"
    >
      {reactions.map((reaction) => (
        <HubTooltip
          key={reaction.emoji}
          kind="description"
          content={<ReactorsSummary target={target} reaction={reaction} naming={naming} localReactorsSummary={localReactorsSummary} />}
        >
          <button
            type="button"
            data-scope="reaction"
            data-part="chip"
            data-mine={reaction.reactedByMe ? "" : undefined}
            aria-pressed={reaction.reactedByMe}
            aria-disabled={onToggle === null ? true : undefined}
            aria-label={text.reactionChipLabel(reaction.emoji, reaction.count, reaction.reactedByMe)}
            onClick={() => onToggle?.(reaction.emoji, !reaction.reactedByMe)}
            className="hub-has-scope hub-scope-reaction hub-has-part hub-part-chip"
          >
            <span data-scope="reaction" data-part="emoji" aria-hidden="true"
              className="hub-has-scope hub-scope-reaction hub-has-part hub-part-emoji"
            >
              <EmojiGlyph char={reaction.emoji} />
            </span>
            <span data-scope="reaction" data-part="count" data-numeric="" aria-hidden="true"
              className="hub-has-scope hub-scope-reaction hub-has-part hub-part-count"
            >
              {reaction.count}
            </span>
          </button>
        </HubTooltip>
      ))}
      {onToggle !== null && (
        <ScopedReactionPicker
          place="bar"
          onPick={(emoji) => onToggle(emoji, true)}
          onOpenChange={onPickerOpenChange}
        />
      )}
    </div>
  );
}

type ReactorsState =
  | { status: "loading" }
  | { status: "ready"; accountIds: string[] }
  | { status: "failed" };

/** Who reacted with one emoji: fetched when the chip's tooltip opens (it mounts only then). */
function ReactorsSummary({
  target,
  reaction,
  naming,
  localReactorsSummary,
}: {
  target?: ScopedReactionTarget;
  reaction: ScopedReaction;
  naming: ScopedAuthorNaming;
  localReactorsSummary?(reaction: ScopedReaction): readonly string[];
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [state, setState] = useState<ReactorsState>({ status: "loading" });
  const spaceId = target?.spaceId;
  const channelId = target?.channelId;
  const messageId = target?.messageId;
  const { emoji, count, reactedByMe } = reaction;
  useEffect(() => {
    let live = true;
    setState({ status: "loading" });
    // One more than the names shown: the reader may be among them and is named apart.
    const limit = SCOPED_REACTORS_SHOWN + 1;
    if (localReactorsSummary !== undefined) {
      setState({ status: "ready", accountIds: [...localReactorsSummary({ emoji, count, reactedByMe })] });
      return () => { live = false; };
    }
    if (spaceId === undefined || channelId === undefined || messageId === undefined) {
      setState({ status: "failed" });
      return () => { live = false; };
    }
    void scopedMessageReactors(spaceId, channelId, messageId, emoji, limit).then(
      (response) => {
        if (live) setState({ status: "ready", accountIds: response.accountIds });
      },
      () => {
        if (live) setState({ status: "failed" });
      },
    );
    return () => {
      live = false;
    };
  }, [channelId, count, emoji, messageId, spaceId, reactedByMe, localReactorsSummary]);

  if (state.status === "loading") return <>{text.reactorsLoading}</>;
  if (state.status === "failed") return <>{text.reactorsFailed}</>;
  const { names, more } = reactorNames(
    state.accountIds,
    count,
    { accountId: naming.localAccountId, reacted: reactedByMe },
    (accountId) => scopedAuthor(accountId, naming).name,
  );
  return <>{text.reactors(names, more, emoji)}</>;
}
