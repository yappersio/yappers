import { anatomyProps } from "../../shared/ui/anatomy";
// The @mention suggestion list (test round 1, T22): a listbox standing above the composer's input,
// one row per person (their picture, their name with the letters typed marked, and "Online" for
// someone who is), the one the keys are on highlighted. DOM focus stays in the input, which names the
// highlighted row (`aria-activedescendant`); a press on a row picks it without taking focus. It is
// the combobox surface the app's listboxes share (`data-scope="combobox"`), so every look dresses
// it as it dresses its other lists, and it portals into the floating layer and registers with the
// layer stack, so Escape and a press outside close it.

import { FloatingPortal } from "@floating-ui/react";
import { useLayoutEffect } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { matchRange } from "../../shared/ui/primitive/HubCombobox";
import { useLayer } from "../../shared/ui/overlay/layerStack";
import { useHubFloating } from "../../shared/ui/overlay/useHubFloating";
import { useLayerRoot } from "../../shared/ui/overlay/useLayerRoot";
import { EmojiGlyph } from "../../shared/ui/EmojiGlyph";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";

import { BotBadge } from "../people/BotBadge";
import type { MentionCandidate } from "./mentionModel";
import type { ChannelCandidate } from "./channelModel";
import type { EmojiEntry } from "./emojiData";
import { emojiName } from "./emojiModel";
import { matchingEmojiShortcode } from "./emojiShortcodeModel";

export type SuggestionCandidate = MentionCandidate | ChannelCandidate | EmojiEntry;

export interface MentionSuggestionListProps {
  /** The composer's bar: the list stands above it. */
  anchor: HTMLElement | null;
  open: boolean;
  items: readonly SuggestionCandidate[];
  /** The letters typed after the "@": the run of a name they match is marked. */
  query: string;
  /** The highlighted row. */
  activeIndex: number;
  /** The listbox's id: the input's `aria-controls`; the rows are `${id}-option-${index}`. */
  listId: string;
  onHover(index: number): void;
  onPick(candidate: SuggestionCandidate): void;
  /** Escape or a press outside closed the list. */
  onDismiss(): void;
  /** `false`: a static specimen (galleries, markup tests), rendered in place. */
  portal?: boolean;
  loading?: boolean;
  failed?: boolean;
  onLoadRetry?(): void;
}

export function MentionSuggestionList({
  anchor,
  open,
  items,
  query,
  activeIndex,
  listId,
  onHover,
  onPick,
  onDismiss,
  portal = true,
  loading = false,
  failed = false,
  onLoadRetry,
}: MentionSuggestionListProps) {
  const { locale, messages } = useI18n();
  const text = messages.composer;
  const staticSpecimen = !portal;
  const root = useLayerRoot("floating");
  const floating = useHubFloating("combobox", {
    open: open && !staticSpecimen,
    placement: "top-start",
    onOpenChange: (next) => {
      if (!next) onDismiss();
    },
  });

  useLayoutEffect(() => {
    floating.refs.setReference(anchor);
  }, [anchor, floating.refs]);

  useLayoutEffect(() => {
    if (!open || staticSpecimen) return;
    floating.refs.floating.current?.querySelector<HTMLElement>('[role="option"][data-highlighted]')
      ?.scrollIntoView({ block: "nearest" });
  }, [activeIndex, floating.refs.floating, open, staticSpecimen]);

  useLayer(open && !staticSpecimen, {
    kind: "combobox",
    element: () => floating.refs.floating.current,
    inside: (target) => anchor?.contains(target) ?? false,
    onDismiss: () => onDismiss(),
  });

  if (items.length === 0 && !loading && !failed) return null;
  const emojiList = loading || failed || "char" in items[0]!;
  const channelList = !emojiList && "channelId" in items[0]!;
  const listLabel = emojiList ? text.emojiSuggestionLabel
    : channelList ? text.channelListLabel : text.mentionListLabel;

  const list = (
    <div
      {...anatomyProps("div", {
...((staticSpecimen
        ? { "data-side": "top" as const, "data-align": "start" as const, "data-positioned": "" }
        : floating.positionerProps)),
"data-scope": "combobox",
"data-part": "positioner",
"data-variant": "mention",
"data-static": staticSpecimen ? "" : undefined
})}
    >
      <div
        id={listId}
        role="listbox"
        aria-busy={loading ? true : undefined}
        aria-label={listLabel}
        data-scope="combobox"
        data-part="content"
        data-variant="mention"
        data-suggestion-kind={emojiList ? "emoji" : channelList ? "channel" : "mention"}
        data-state="open"
        data-status={staticSpecimen ? "open" : floating.status}
        data-side={staticSpecimen ? "top" : floating.side}
        data-align={staticSpecimen ? "start" : floating.align} className="hub-has-scope hub-scope-combobox hub-has-part hub-part-content"
      >
        <div data-scope="combobox" data-part="viewport" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-viewport">
          {(loading || failed) && <div data-scope="combobox" data-part="emoji-loading" role="status" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-emoji-loading">
            {loading ? <HubSpinner size={20} label={text.emojiLoading} /> : <>
              <span>{text.emojiLoadFailed}</span>
              <HubButton type="button" variant="link" size="xs" onPointerDown={(event) => event.preventDefault()}
                onClick={onLoadRetry}>{text.emojiRetry}</HubButton>
            </>}
          </div>}
          {items.map((item, index) => {
            const emoji = "char" in item;
            const channel = !emoji && "channelId" in item;
            const person = (!emoji && !channel ? item : null) as MentionCandidate | null;
            const label = emoji ? `:${matchingEmojiShortcode(item, query)}:` : item.name;
            const name = emoji ? emojiName(item, locale) : null;
            const match = matchRange(label, query);
            const characters = [...label];
            const key = emoji ? item.char : channel ? item.channelId : person!.accountId;
            return (
              <div
                key={key}
                id={`${listId}-option-${index}`}
                role="option"
                aria-selected={index === activeIndex}
                data-scope="combobox"
                data-part="item"
                data-variant="mention"
                data-value={key}
                data-highlighted={index === activeIndex ? "" : undefined}
                data-online={person?.online === true ? "" : undefined}
                onPointerMove={() => {
                  if (index !== activeIndex) onHover(index);
                }}
                // Pressing a row must not take focus from the input.
                onPointerDown={(event) => event.preventDefault()}
                onClick={() => onPick(item)} className="hub-has-scope hub-scope-combobox hub-has-part hub-part-item"
              >
                <span data-scope="combobox" data-part="item-avatar" aria-hidden="true" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-item-avatar">
                  {emoji ? <span data-scope="combobox" data-part="item-emoji" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-item-emoji"><EmojiGlyph char={item.char} /></span> :
                    channel ? <span data-scope="combobox" data-part="item-channel" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-item-channel">#</span> :
                    <HubAvatar seed={person!.accountId} name={person!.name} size="sm" standalone={false} />}
                </span>
                <span data-scope="combobox" data-part="item-text" dir="auto" data-truncate="" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-item-text">
                  {match === null ? (
                    label
                  ) : (
                    <>
                      {characters.slice(0, match[0]).join("")}
                      <mark data-scope="combobox" data-part="item-match" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-item-match">
                        {characters.slice(match[0], match[1]).join("")}
                      </mark>
                      {characters.slice(match[1]).join("")}
                    </>
                  )}
                  {name !== null && <span data-scope="combobox" data-part="item-emoji-name"
                    data-type="caption" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-item-emoji-name">{name}</span>}
                </span>
                {person?.bot === true && <BotBadge ai={person.ai === true} />}
                {person?.online === true && (
                  <span data-scope="combobox" data-part="item-status" data-type="meta" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-item-status">
                    {text.mentionOnline}
                  </span>
                )}
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );

  if (staticSpecimen) return open ? list : null;
  return floating.mounted ? <FloatingPortal root={root}>{list}</FloatingPortal> : null;
}
