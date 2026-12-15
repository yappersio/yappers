// The shared mention and emoji shortcode suggestions (T22/T63): follows the caret, opens the list
// while an "@" or a ":" prefix is being typed, takes Arrow Up and Down, Enter and Tab (which pick) and
// Escape (which closes it, keeping the text) from the input, and writes the picked name into the
// draft. The composer hands `onKeyDown`, `onSelect` and `inputAria` to `HubComposer`, calls
// `follow` whenever the draft changes, and puts `list` in its tree.

import {
  useCallback,
  useEffect,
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
import {
  applyChannel,
  channelMatches,
  findChannelToken,
  type ChannelCandidate,
} from "./channelModel";
import { MentionSuggestionList, type SuggestionCandidate } from "./MentionSuggestionList";
import { currentSelection } from "./useDraftEditor";
import { applyEmojiShortcode, emojiShortcodeMatches, findEmojiShortcodeToken,
  replaceCompletedEmoji } from "./emojiShortcodeModel";
import { readRecentEmoji, recordRecentEmoji, selectEmojiTone } from "./emojiModel";
import { adjustReferences, pickedReference } from "./referenceModel";
import { fittingReferences, type ComposerDraft } from "./composerDraft";
import type { SpaceReference } from "../../state/sendIntents";
import { getLoadedEmojiCatalog, loadEmojiCatalog, useEmojiCatalog, type EmojiCatalog } from "./emojiCatalog";
import { emojiToneStore, useEmojiTone } from "./emojiToneStore";
import { createPendingEmojiInput, type PendingEmojiTicket } from "./emojiPendingInput";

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
  /**
   * The people picked from the list whose "@name" `text` still holds, at most `MAX_PICKED_MENTIONS`
   * of them (P-PRESENCE-SCALE D4: each is told of the message). Picks start over with each context.
   */
  picked(text: string): string[];
  /**
   * #220: the channel and member references picked from the list whose spans `text` still holds,
   * in ascending order.
   */
  references(text: string): SpaceReference[];
  /** The draft `text` makes with the picked references adjusted to it (a send's view of the field). */
  draftOf(text: string): ComposerDraft;
  /**
   * The field now holds `draft` (a send cleared it or gave it back, a kept draft reopened): its
   * references are the picks, set as given rather than guessed from a diff.
   */
  adopt(draft: ComposerDraft): void;
}

/** The most picked people one message tells (`MENTION_NOTICE_ACCOUNTS`). */
export const MAX_PICKED_MENTIONS = 8;

type SuggestionKey = Pick<KeyboardEvent<HTMLTextAreaElement>,
  "key" | "keyCode" | "shiftKey" | "ctrlKey" | "altKey" | "metaKey" | "nativeEvent" | "preventDefault">;

/** An open loading or failed emoji session keeps selection keys away from the composer. */
export function handleMentionSuggestionKey(event: SuggestionKey, {
  open, count, activeIndex, onActive, onPick, onDismiss,
}: { open: boolean; count: number; activeIndex: number; onActive(index: number): void;
  onPick(index: number): void; onDismiss(): void }): void {
  if (!open || event.nativeEvent.isComposing || event.keyCode === 229 ||
    event.ctrlKey || event.altKey || event.metaKey) return;
  if (event.key === "Escape") { event.preventDefault(); onDismiss(); return; }
  switch (event.key) {
    case "ArrowDown":
      event.preventDefault();
      if (count > 0) onActive((activeIndex + 1) % count);
      break;
    case "ArrowUp":
      event.preventDefault();
      if (count > 0) onActive((activeIndex - 1 + count) % count);
      break;
    case "Enter":
    case "Tab":
      if (event.shiftKey) return;
      event.preventDefault();
      if (count > 0) onPick(activeIndex);
      break;
    default:
  }
}

export function useMentionSuggest({
  enabled,
  value,
  inputRef,
  candidates,
  channels = [],
  edit,
  contextKey = "",
}: {
  /** False where nothing can be mentioned (an edit, a channel the reader may not write in). */
  enabled: boolean;
  value: string;
  inputRef: RefObject<HTMLTextAreaElement | null>;
  candidates: readonly MentionCandidate[];
  /** The text channels this Space shows the reader; a "#" offers them (#220). */
  channels?: readonly ChannelCandidate[];
  /** Writes a picked name into the draft (`useDraftEditor`). */
  edit(next: string, caret: number): void;
  contextKey?: string;
}): MentionSuggest {
  const listId = useId();
  const [caret, setCaret] = useState(0);
  const [active, setActive] = useState(0);
  const [closed, setClosed] = useState<{ start: number; query: string; kind: string } | null>(null);
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const composing = useRef(false);
  const lifetime = useRef(createPendingEmojiInput());
  const pending = useRef<PendingEmojiTicket | null>(null);
  const latest = useRef({ enabled, contextKey });
  latest.current = { enabled, contextKey };
  const tone = useEmojiTone();
  const picks = useRef(new Map<string, string>());
  // #220: the spans the "#" and "@" pickers wrote, adjusted as the draft changes.
  const chosen = useRef<{ value: string; references: SpaceReference[] }>({
    value,
    references: [],
  });
  if (chosen.current.value !== value) {
    chosen.current = {
      value,
      references: adjustReferences(chosen.current.value, value, chosen.current.references),
    };
  }
  // A new context starts the picks over. An Activity re-show runs this again for the same context:
  // the picks it held while hidden are still the draft's, and stay.
  const context = useRef<string | null>(null);
  useEffect(() => {
    if (context.current === contextKey) return;
    context.current = contextKey;
    chosen.current = { value, references: [] };
    picks.current.clear();
  }, [contextKey]);
  useEffect(() => () => { lifetime.current.cancel(); pending.current = null; }, [contextKey]);

  // The list stands above the composer's bar, which exists once the input does.
  useLayoutEffect(() => {
    const bar = inputRef.current?.closest<HTMLElement>('[data-scope="composer"][data-part="bar"]');
    setAnchor(bar ?? inputRef.current);
  }, [inputRef]);

  const mention = enabled ? findMentionToken(value, caret) : null;
  const channel = enabled ? findChannelToken(value, caret) : null;
  const emoji = enabled && !composing.current ? findEmojiShortcodeToken(value, caret) : null;
  const catalogState = useEmojiCatalog(emoji !== null);
  const { catalog } = catalogState;
  const typed = emoji !== null && (!emoji.closed || catalog === null)
    ? { ...emoji, kind: "emoji" as const } : null;
  const marked = [
    ...(mention === null ? [] : [{ ...mention, kind: "mention" as const }]),
    ...(channel === null ? [] : [{ ...channel, kind: "channel" as const }]),
    ...(typed === null ? [] : [typed]),
  ];
  const token = marked.reduce<(typeof marked)[number] | null>(
    (latest, next) => latest === null || next.start > latest.start ? next : latest,
    null,
  );
  const query = token?.query ?? null;
  const kind = token?.kind ?? null;
  const tokenKey = token === null ? null : `${token.kind}:${token.start}:${token.query}`;
  const recents = useMemo(() => readRecentEmoji(), [tokenKey]);
  const matches = useMemo<readonly SuggestionCandidate[]>(
    () => {
      if (query === null) return [];
      if (kind === "channel") return channelMatches(channels, query);
      if (kind !== "emoji") return mentionMatches(candidates, query);
      if (catalog === null) return [];
      const seen = new Set<string>();
      return emojiShortcodeMatches(query, recents, 8, catalog).map((entry) => selectEmojiTone(entry, tone, catalog))
        .filter((entry) => {
          if (seen.has(entry.char)) return false;
          seen.add(entry.char); return true;
        });
    },
    [candidates, catalog, channels, kind, query, recents, tone],
  );
  const loading = kind === "emoji" && (catalogState.phase === "idle" || catalogState.phase === "loading");
  const failed = kind === "emoji" && catalogState.phase === "failed";
  const offered = failed ? [] : matches;
  // Escape (or a pick) closes the list for the mention as it stands; other letters open it again.
  if (token === null && closed !== null) setClosed(null);
  const hidden = token !== null && closed !== null && closed.start === token.start &&
    closed.query === token.query && closed.kind === token.kind;
  const open = token !== null && (offered.length > 0 || loading || failed) && !hidden;

  // A new mention or new letters start on the first row again.
  const [seen, setSeen] = useState(tokenKey);
  if (seen !== tokenKey) {
    setSeen(tokenKey);
    setActive(0);
  }
  const activeIndex = Math.min(active, Math.max(offered.length - 1, 0));

  const pick = useCallback(
    (candidate: SuggestionCandidate) => {
      if (token === null || ("char" in candidate && candidate.group === 2)) return;
      const result = token.kind === "emoji" && "char" in candidate
        ? applyEmojiShortcode(value, token, candidate)
        : token.kind === "channel" && "channelId" in candidate
          ? applyChannel(value, token, candidate)
          : token.kind === "mention" && "accountId" in candidate
            ? applyMention(value, token, candidate) : null;
      if (result === null) return;
      lifetime.current.cancel(); pending.current = null;
      if ("char" in candidate) recordRecentEmoji(candidate.char);
      else if ("accountId" in candidate) picks.current.set(candidate.accountId, candidate.name);
      const reference =
        token.kind === "channel" && "channelId" in candidate
          ? pickedReference(token.start, "#", candidate.name, "channel", candidate.channelId)
          : token.kind === "mention" && "accountId" in candidate
            ? pickedReference(token.start, "@", candidate.name, "member", candidate.accountId)
            : null;
      if (reference !== null) {
        chosen.current = {
          value: result.value,
          references: [
            ...chosen.current.references.filter(
              (held) => held.end <= reference.start || held.start >= reference.end,
            ),
            reference,
          ].sort((left, right) => left.start - right.start),
        };
      }
      setCaret(result.caret);
      // The name written stays a match for itself: the list must not open again on it.
      const after = token.kind === "channel" ? findChannelToken(result.value, result.caret)
        : findMentionToken(result.value, result.caret);
      const afterKind = token.kind === "channel" ? "channel" as const : "mention" as const;
      setClosed(after === null ? null : { start: after.start, query: after.query, kind: afterKind });
      edit(result.value, result.caret);
    },
    [edit, token, value],
  );

  const dismiss = useCallback(() => {
    lifetime.current.cancel(); pending.current = null;
    if (token !== null) setClosed({ start: token.start, query: token.query, kind: token.kind });
  }, [token]);

  const complete = useCallback((next: string, at: number, catalog: EmojiCatalog) => {
    const input = inputRef.current;
    const found = replaceCompletedEmoji(next, at, input?.value ?? "", catalog);
    const token = findEmojiShortcodeToken(next, at);
    if (found === null || token === null || found.entry.group === 2) return;
    const chosen = selectEmojiTone(found.entry, emojiToneStore.getState().tone, catalog);
    const replacement = applyEmojiShortcode(next, token, chosen);
    if (replacement === null) return;
    recordRecentEmoji(chosen.char);
    setCaret(replacement.caret);
    edit(replacement.value, replacement.caret);
  }, [edit, inputRef]);

  const finish = useCallback((ticket: PendingEmojiTicket, catalog: EmojiCatalog) => {
    const input = inputRef.current;
    const valid = lifetime.current.consume(ticket, { value: input?.value ?? "", start: input?.selectionStart ?? -1,
      end: input?.selectionEnd ?? -1, context: latest.current.contextKey, enabled: latest.current.enabled,
      focused: input !== null && input.ownerDocument.activeElement === input, composing: composing.current });
    if (pending.current === ticket) pending.current = null;
    if (valid) complete(ticket.value, ticket.caret, catalog);
  }, [complete, inputRef]);

  const follow = useCallback(
    (next: string) => {
      lifetime.current.cancel(); pending.current = null;
      const selection = currentSelection(inputRef.current, next);
      setCaret(selection.start === selection.end ? selection.start : -1);
      if (!enabled || composing.current || selection.start !== selection.end || inputRef.current?.value !== next) return;
      const token = findEmojiShortcodeToken(next, selection.start);
      if (token === null || !token.closed) return;
      const catalog = getLoadedEmojiCatalog();
      if (catalog !== null) complete(next, selection.start, catalog);
      else {
        const ticket = lifetime.current.begin(next, selection.start, contextKey);
        pending.current = ticket;
        void loadEmojiCatalog().then((catalog) => finish(ticket, catalog), () => undefined);
      }
    },
    [complete, contextKey, enabled, finish, inputRef],
  );

  const onSelect = useCallback((event: SyntheticEvent<HTMLTextAreaElement>) => {
    const input = event.currentTarget;
    const ticket = pending.current;
    if (ticket !== null && (input.value !== ticket.value || input.selectionStart !== ticket.caret || input.selectionEnd !== ticket.caret)) {
      lifetime.current.cancel(); pending.current = null;
    }
    // A range is selected: nothing is being typed.
    setCaret(input.selectionStart === input.selectionEnd ? input.selectionStart : -1);
  }, []);

  const onKeyDown = useCallback(
    (event: KeyboardEvent<HTMLTextAreaElement>) => {
      composing.current = event.nativeEvent.isComposing || event.keyCode === 229;
      if (composing.current) { lifetime.current.cancel(); pending.current = null; }
      handleMentionSuggestionKey(event, { open, count: offered.length, activeIndex,
        onActive: setActive, onDismiss: dismiss, onPick: (index) => {
          const picked = offered[index]; if (picked !== undefined) pick(picked);
        } });
    },
    [activeIndex, dismiss, offered, open, pick],
  );

  const list = (
    <MentionSuggestionList
      anchor={anchor}
      open={open}
      items={offered}
      loading={loading}
      failed={failed}
      onLoadRetry={() => {
        inputRef.current?.focus({ preventScroll: true });
        const ticket = pending.current;
        void loadEmojiCatalog().then((catalog) => {
          if (ticket !== null) finish(ticket, catalog);
        }, () => undefined);
      }}
      query={query ?? ""}
      activeIndex={activeIndex}
      listId={listId}
      onHover={setActive}
      onPick={pick}
      onDismiss={dismiss}
    />
  );

  const picked = useCallback(
    (text: string) =>
      [...picks.current]
        .filter(([, name]) => text.includes(`@${name}`))
        .map(([accountId]) => accountId)
        .slice(0, MAX_PICKED_MENTIONS),
    [],
  );

  const references = useCallback(
    (text: string) => chosen.current.references.filter((reference) => reference.end <= text.length),
    [],
  );

  const draftOf = useCallback((text: string): ComposerDraft => {
    const held = chosen.current;
    const adjusted = held.value === text ? held.references : adjustReferences(held.value, text, held.references);
    return { text, references: fittingReferences(text, adjusted) };
  }, []);

  const adopt = useCallback((draft: ComposerDraft) => {
    chosen.current = { value: draft.text, references: fittingReferences(draft.text, draft.references) };
    // A person picked in a draft given back is told again (`picked` still checks the text names them).
    for (const reference of chosen.current.references) {
      if (reference.kind === "member") picks.current.set(reference.id, draft.text.slice(reference.start + 1, reference.end));
    }
  }, []);

  return {
    picked,
    references,
    draftOf,
    adopt,
    list,
    follow,
    onKeyDown,
    onSelect,
    inputAria: open
      ? {
          "aria-autocomplete": "list",
          "aria-controls": listId,
          "aria-activedescendant": offered.length > 0 ? `${listId}-option-${activeIndex}` : undefined,
        }
      : {},
    open,
  };
}
