// The shared mention and emoji shortcode suggestions (T22/T63): follows the caret, opens the list
// while an "@" or a ":" prefix is being typed, takes Arrow Up and Down, Enter and Tab (which pick) and
// Escape (which closes it, keeping the text) from the input, and writes the picked name into the
// draft. The composer hands `onKeyDown`, `onSelect` and `inputAria` to `HubComposer`, calls
// `follow` whenever the draft changes, and puts `list` in its tree.

import {
  useCallback,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
  type SyntheticEvent,
} from "react";

import {
  applyMention,
  findMentionToken,
  mentionMatches,
  type MentionCandidate,
} from "./mentionModel";
import { MentionSuggestionList, type SuggestionCandidate } from "./MentionSuggestionList";
import { currentSelection } from "./useDraftEditor";
import { applyEmojiShortcode, emojiShortcodeMatches, findEmojiShortcodeToken,
  replaceCompletedEmoji } from "./emojiShortcodeModel";
import { pushRecentEmoji, readRecentEmoji, writeRecentEmoji } from "./emojiModel";

export interface MentionSuggest {
  /** The list, to put in the composer's tree. */
  list: ReactNode;
  /** The draft changed (typed, pasted, cleared): follow the caret and the letters. */
  follow(next: string): void;
  /** The input's key handler: takes the keys the open list needs. */
  onKeyDown(event: KeyboardEvent<HTMLTextAreaElement>): void;
  /** The input's caret handler. */
  onSelect(event: SyntheticEvent<HTMLTextAreaElement>): void;
  /** The input's wiring to the open list. */
  inputAria: {
    "aria-autocomplete"?: "list";
    "aria-controls"?: string;
    "aria-activedescendant"?: string;
  };
  open: boolean;
}

export function useMentionSuggest({
  enabled,
  value,
  inputRef,
  candidates,
  edit,
}: {
  /** False where nothing can be mentioned (an edit, a channel the reader may not write in). */
  enabled: boolean;
  value: string;
  inputRef: RefObject<HTMLTextAreaElement | null>;
  candidates: readonly MentionCandidate[];
  /** Writes a picked name into the draft (`useDraftEditor`). */
  edit(next: string, caret: number): void;
}): MentionSuggest {
  const listId = useId();
  const [caret, setCaret] = useState(0);
  const [active, setActive] = useState(0);
  const [closed, setClosed] = useState<{ start: number; query: string; kind: string } | null>(null);
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const composing = useRef(false);

  // The list stands above the composer's bar, which exists once the input does.
  useLayoutEffect(() => {
    const bar = inputRef.current?.closest<HTMLElement>('[data-scope="composer"][data-part="bar"]');
    setAnchor(bar ?? inputRef.current);
  }, [inputRef]);

  const mention = enabled ? findMentionToken(value, caret) : null;
  const emoji = enabled && !composing.current ? findEmojiShortcodeToken(value, caret) : null;
  const token = emoji !== null && !emoji.closed && (mention === null || emoji.start > mention.start)
    ? { ...emoji, kind: "emoji" as const } : mention === null ? null :
      { ...mention, kind: "mention" as const };
  const query = token?.query ?? null;
  const kind = token?.kind ?? null;
  const tokenKey = token === null ? null : `${token.kind}:${token.start}:${token.query}`;
  const recents = useMemo(() => readRecentEmoji(), [tokenKey]);
  const matches = useMemo<readonly SuggestionCandidate[]>(
    () => query === null ? [] : kind === "emoji" ? emojiShortcodeMatches(query, recents) :
      mentionMatches(candidates, query),
    [candidates, kind, query, recents],
  );
  // Escape (or a pick) closes the list for the mention as it stands; other letters open it again.
  if (token === null && closed !== null) setClosed(null);
  const hidden = token !== null && closed !== null && closed.start === token.start &&
    closed.query === token.query && closed.kind === token.kind;
  const open = token !== null && matches.length > 0 && !hidden;

  // A new mention or new letters start on the first row again.
  const [seen, setSeen] = useState(tokenKey);
  if (seen !== tokenKey) {
    setSeen(tokenKey);
    setActive(0);
  }
  const activeIndex = Math.min(active, Math.max(matches.length - 1, 0));

  const pick = useCallback(
    (candidate: SuggestionCandidate) => {
      if (token === null) return;
      const result = token.kind === "emoji" && "char" in candidate
        ? applyEmojiShortcode(value, token, candidate)
        : token.kind === "mention" && "accountId" in candidate
          ? applyMention(value, token, candidate) : null;
      if (result === null) return;
      if ("char" in candidate) writeRecentEmoji(pushRecentEmoji(readRecentEmoji(), candidate.char));
      setCaret(result.caret);
      // The name written stays a match for itself: the list must not open again on it.
      const after = findMentionToken(result.value, result.caret);
      setClosed(after === null ? null : { start: after.start, query: after.query, kind: "mention" });
      edit(result.value, result.caret);
    },
    [edit, token, value],
  );

  const dismiss = useCallback(() => {
    if (token !== null) setClosed({ start: token.start, query: token.query, kind: token.kind });
  }, [token]);

  const follow = useCallback(
    (next: string) => {
      const selection = currentSelection(inputRef.current, next);
      const replacement = enabled && !composing.current && selection.start === selection.end
        ? replaceCompletedEmoji(next, selection.start, inputRef.current?.value ?? "") : null;
      if (replacement !== null) {
        writeRecentEmoji(pushRecentEmoji(readRecentEmoji(), replacement.entry.char));
        setCaret(replacement.caret);
        edit(replacement.value, replacement.caret);
      } else setCaret(selection.start === selection.end ? selection.start : -1);
    },
    [edit, enabled, inputRef],
  );

  const onSelect = useCallback((event: SyntheticEvent<HTMLTextAreaElement>) => {
    const input = event.currentTarget;
    // A range is selected: nothing is being typed.
    setCaret(input.selectionStart === input.selectionEnd ? input.selectionStart : -1);
  }, []);

  const onKeyDown = useCallback(
    (event: KeyboardEvent<HTMLTextAreaElement>) => {
      composing.current = event.nativeEvent.isComposing || event.keyCode === 229;
      if (!open || composing.current) return;
      if (event.ctrlKey || event.altKey || event.metaKey) return;
      const count = matches.length;
      switch (event.key) {
        case "ArrowDown":
          event.preventDefault();
          setActive((activeIndex + 1) % count);
          break;
        case "ArrowUp":
          event.preventDefault();
          setActive((activeIndex - 1 + count) % count);
          break;
        case "Enter":
        case "Tab": {
          if (event.shiftKey) return;
          event.preventDefault();
          const picked = matches[activeIndex];
          if (picked !== undefined) pick(picked);
          break;
        }
        case "Escape":
          event.preventDefault();
          dismiss();
          break;
        default:
      }
    },
    [activeIndex, dismiss, matches, open, pick],
  );

  const list = (
    <MentionSuggestionList
      anchor={anchor}
      open={open}
      items={matches}
      query={query ?? ""}
      activeIndex={activeIndex}
      listId={listId}
      onHover={setActive}
      onPick={pick}
      onDismiss={dismiss}
    />
  );

  return {
    list,
    follow,
    onKeyDown,
    onSelect,
    inputAria: open
      ? {
          "aria-autocomplete": "list",
          "aria-controls": listId,
          "aria-activedescendant": `${listId}-option-${activeIndex}`,
        }
      : {},
    open,
  };
}
