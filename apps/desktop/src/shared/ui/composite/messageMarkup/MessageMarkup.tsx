// Draws a parsed message (`markupParser.ts`) as React nodes: paragraphs, quotes and code blocks,
// with bold, italic, underline, strike-through, spoilers, code, addresses and mention pills in
// them. It builds elements only, from strings it puts into text nodes, so nothing in a message
// can become markup of the page. Each paragraph sets its own direction (`dir="auto"`), the text
// stays selectable (the row's body sets `data-selectable`), and a paragraph keeps its line breaks
// (the body's `white-space`).
//
// An address is a real link (focusable, named by its own text) that never navigates by itself: a
// press asks the owner (`onOpenLink`), which asks the reader first. What follows the last line of
// text in the row (the edited marker, the inline delivery tick) is `trailing`, drawn inside the
// last paragraph so it stays on that line, or in a paragraph of its own after a quote or a code
// block.

import { Fragment, type ReactNode } from "react";
import { EmojiText } from "../../EmojiGlyph";
import { isMobileRuntime } from "../../../platform/mobileRuntime";

import type { BlockNode, InlineNode, MarkupDocument } from "./markupTypes";
import { MarkupCodeBlock } from "./MarkupCodeBlock";
import { MarkupSpoiler } from "./MarkupSpoiler";
import type { AtomNode, LinkNode } from "./markupText";
import { findMentions, type MentionDirectory } from "./mentionMatch";
import { findChannelMentions, type ChannelMentionDirectory } from "./channelMention";

export interface MessageMarkupProps {
  document: MarkupDocument;
  /** The names a "@name" draws as a pill; without it every "@name" is text. */
  mentions?: MentionDirectory | null;
  /** The channels a "#name" draws as a chip; without it every "#name" is text. */
  channels?: ChannelMentionDirectory | null;
  /** Opens a channel chip. */
  onOpenChannel?(channelId: string): void;
  /** An address was pressed. */
  onOpenLink(link: LinkNode): void;
  /** How an atom draws; without it, as its text. */
  renderAtom?(atom: AtomNode): ReactNode;
  /** Follows the last line of text. */
  trailing?: ReactNode;
}

interface Environment {
  mentions: MentionDirectory | null;
  channels: ChannelMentionDirectory | null;
  onOpenChannel: ((channelId: string) => void) | undefined;
  onOpenLink(link: LinkNode): void;
  renderAtom: ((atom: AtomNode) => ReactNode) | undefined;
}

type TextSpan =
  | { start: number; end: number; kind: "mention"; self: boolean }
  | { start: number; end: number; kind: "channel"; channelId: string; name: string };

/** The mentions and channel mentions in one text, in reading order, without overlaps. */
function textSpans(text: string, environment: Environment): TextSpan[] {
  const found: TextSpan[] = [];
  if (environment.mentions !== null) {
    for (const span of findMentions(text, environment.mentions)) {
      found.push({ ...span, kind: "mention" });
    }
  }
  if (environment.channels !== null) {
    for (const span of findChannelMentions(text, environment.channels)) {
      found.push({ start: span.start, end: span.end, kind: "channel",
        channelId: span.target.channelId, name: span.target.name });
    }
  }
  found.sort((left, right) => left.start - right.start || right.end - left.end);
  const spans: TextSpan[] = [];
  let cursor = 0;
  for (const span of found) {
    if (span.start < cursor) continue;
    spans.push(span);
    cursor = span.end;
  }
  return spans;
}

function renderText(text: string, environment: Environment, key: string): ReactNode {
  const spans = text.includes("#") || text.includes("@") ? textSpans(text, environment) : [];
  if (spans.length === 0) return <EmojiText text={text} />;
  const parts: ReactNode[] = [];
  let cursor = 0;
  spans.forEach((span, index) => {
    if (span.start > cursor) parts.push(<EmojiText key={`${key}:text:${index}`} text={text.slice(cursor, span.start)} />);
    if (span.kind === "mention") {
      parts.push(
        <span
          key={`${key}:${index}`}
          data-scope="message-markup"
          data-part="mention"
          data-self={span.self ? "" : undefined}
          className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-mention"
        >
          <EmojiText text={text.slice(span.start, span.end)} />
        </span>,
      );
    } else {
      parts.push(
        <button
          key={`${key}:${index}`}
          type="button"
          dir="auto"
          data-scope="message-markup"
          data-part="channel-mention"
          data-channel-id={span.channelId}
          data-user-text={span.name.length > 0 ? "" : undefined}
          onClick={(event) => {
            event.preventDefault();
            environment.onOpenChannel?.(span.channelId);
          }}
          className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-channel-mention"
        >
          <span aria-hidden="true">#</span><EmojiText text={span.name} />
        </button>,
      );
    }
    cursor = span.end;
  });
  if (cursor < text.length) parts.push(<EmojiText key={`${key}:text:last`} text={text.slice(cursor)} />);
  return parts;
}

function renderInline(
  nodes: readonly InlineNode[],
  environment: Environment,
  prefix: string,
): ReactNode[] {
  return nodes.map((node, index) => {
    const key = `${prefix}.${index}`;
    switch (node.kind) {
      case "text":
        return <Fragment key={key}>{renderText(node.text, environment, key)}</Fragment>;
      case "code":
        return (
          <code key={key} data-scope="message-markup" data-part="code" dir="ltr"
            className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-code"
          >
            {node.text}
          </code>
        );
      case "link":
        return (
          <a
            key={key}
            href={node.href}
            rel="noreferrer noopener"
            dir="ltr"
            data-scope="message-markup"
            data-part="link"
            onClick={(event) => {
              // The address opens only after the reader has been asked; the page never navigates.
              event.preventDefault();
              environment.onOpenLink(node);
            }}
            onAuxClick={(event) => event.preventDefault()}
            className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-link"
          >
            {node.text}
          </a>
        );
      case "atom":
        return <Fragment key={key}>{environment.renderAtom?.(node) ?? node.text}</Fragment>;
      case "styled": {
        const children = renderInline(node.children, environment, key);
        switch (node.style) {
          case "bold":
            return (
              <strong key={key} data-scope="message-markup" data-part="bold"
                className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-bold"
              >
                {children}
              </strong>
            );
          case "italic":
            return (
              <em key={key} data-scope="message-markup" data-part="italic"
                className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-italic"
              >
                {children}
              </em>
            );
          case "underline":
            return (
              <u key={key} data-scope="message-markup" data-part="underline"
                className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-underline"
              >
                {children}
              </u>
            );
          case "strike":
            return (
              <s key={key} data-scope="message-markup" data-part="strike"
                className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-strike"
              >
                {children}
              </s>
            );
          case "spoiler":
            return <MarkupSpoiler key={key}>{children}</MarkupSpoiler>;
        }
      }
    }
  });
}

function renderBlock(
  block: BlockNode,
  environment: Environment,
  key: string,
  trailing: ReactNode,
): ReactNode {
  switch (block.kind) {
    case "paragraph":
      return (
        <p key={key} dir="auto" data-scope="message-markup" data-part="paragraph"
          className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-paragraph"
        >
          {block.children.length > 0 && (
            <span data-scope="message-markup" data-part="text" dir="auto"
              className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-text"
            >
              {renderInline(block.children, environment, key)}
            </span>
          )}
          {trailing !== null && isMobileRuntime() && (
            // m54: an invisible copy of the trailing meta reserves its width at the end of the
            // text, so only the last line leaves room; the visible meta is positioned there.
            <span aria-hidden="true" data-scope="message-markup" data-part="meta-spacer"
              className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-meta-spacer"
            >
              {trailing}
            </span>
          )}
          {trailing}
        </p>
      );
    case "quote":
      return (
        <blockquote key={key} data-scope="message-markup" data-part="quote"
          className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-quote"
        >
          {block.children.map((child, index) =>
            renderBlock(child, environment, `${key}.${index}`, null),
          )}
        </blockquote>
      );
    case "code":
      return <MarkupCodeBlock key={key} code={block.text} language={block.language} />;
  }
}

export function MessageMarkup({
  document,
  mentions = null,
  channels = null,
  onOpenChannel,
  onOpenLink,
  renderAtom,
  trailing = null,
}: MessageMarkupProps) {
  const environment: Environment = { mentions, channels, onOpenChannel, onOpenLink, renderAtom };
  const lastIndex = document.length - 1;
  const joinsLastLine = document[lastIndex]?.kind === "paragraph";
  return (
    <>
      {document.map((block, index) =>
        renderBlock(
          block,
          environment,
          String(index),
          joinsLastLine && index === lastIndex ? trailing : null,
        ),
      )}
      {!joinsLastLine && trailing !== null && (
        <p dir="auto" data-scope="message-markup" data-part="paragraph"
          className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-paragraph"
        >
          {trailing}
        </p>
      )}
    </>
  );
}
