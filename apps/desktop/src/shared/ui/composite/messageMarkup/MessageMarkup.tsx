// Draws a parsed message (`markupParser.ts`) as React nodes: paragraphs, quotes and code blocks,
// with bold, italic, underline, strike-through, spoilers, code, addresses and mention pills in
// them. It builds elements only, from strings it puts into text nodes, so nothing in a message
// can become markup of the page. Each paragraph sets its own direction (`dir="auto"`), the text
// stays selectable (the row's body sets `data-selectable`), and a paragraph keeps its line breaks
// (the body's `white-space`).
//
// #220: a `#channel`, `@person` or `@role` chip is drawn from the message's references, never by
// matching a name at render time. The spans are UTF-16 units of this same shown text.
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
import { referencesIn, type MessageTextReference } from "./messageReferences";

export interface MessageMarkupProps {
  document: MarkupDocument;
  /** The names a "@name" draws as a pill; without it every "@name" is text. */
  mentions?: MentionDirectory | null;
  /** #220: the message's references, spans of its shown text. */
  references?: readonly MessageTextReference[];
  /** Opens a channel chip. */
  onOpenChannel?(channelId: string): void;
  /** The channel's current name, so a renamed channel shows its new name. */
  channelName?(channelId: string): string | undefined;
  /** A member's current name, so a member mention follows a rename. */
  memberName?(accountId: string): string | undefined;
  /** Opens a member mention's profile. */
  onOpenMember?(accountId: string, anchor?: HTMLElement | null): void;
  /** A role's current name. */
  roleName?(roleId: string): string | undefined;
  /** The neutral chip's text and accessible name (copy). */
  unknownChannelLabel?: string;
  unknownChannelAccessibleLabel?: string;
  /** An address was pressed. */
  onOpenLink(link: LinkNode): void;
  /** How an atom draws; without it, as its text. */
  renderAtom?(atom: AtomNode): ReactNode;
  /** Follows the last line of text. */
  trailing?: ReactNode;
}

interface Environment {
  mentions: MentionDirectory | null;
  references: readonly MessageTextReference[];
  onOpenChannel: ((channelId: string) => void) | undefined;
  channelName: ((channelId: string) => string | undefined) | undefined;
  memberName: ((accountId: string) => string | undefined) | undefined;
  onOpenMember: ((accountId: string, anchor?: HTMLElement | null) => void) | undefined;
  roleName: ((roleId: string) => string | undefined) | undefined;
  unknownChannelLabel: string;
  unknownChannelAccessibleLabel: string;
  onOpenLink(link: LinkNode): void;
  renderAtom: ((atom: AtomNode) => ReactNode) | undefined;
}

type TextSpan =
  | { start: number; end: number; kind: "mention"; self: boolean }
  | { start: number; end: number; kind: "reference"; reference: MessageTextReference };

/** A width in UTF-16 code units, what a JS string index counts. */
interface Offset {
  value: number;
}

/** The mentions and references in one text, in reading order, without overlaps. */
function textSpans(text: string, offset: Offset, environment: Environment): TextSpan[] {
  const found: TextSpan[] = [];
  if (environment.mentions !== null) {
    for (const span of findMentions(text, environment.mentions)) {
      found.push({ ...span, kind: "mention" });
    }
  }
  for (const reference of referencesIn(text, offset.value, environment.references)) {
    found.push({ start: reference.start, end: reference.end, kind: "reference", reference });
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

function renderReference(
  text: string,
  span: Extract<TextSpan, { kind: "reference" }>,
  environment: Environment,
  key: string,
): ReactNode {
  const { reference } = span;
  const written = text.slice(span.start, span.end);
  if (reference.kind === "unknownChannel" || reference.kind === "unknownRole") {
    return (
      <span
        key={key}
        dir="auto"
        data-scope="message-markup"
        data-part="channel-mention"
        data-user-text=""
        aria-label={
          reference.kind === "unknownChannel"
            ? environment.unknownChannelAccessibleLabel
            : undefined
        }
        className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-channel-mention"
      >
        {reference.kind === "unknownChannel" ? environment.unknownChannelLabel : written}
      </span>
    );
  }
  if (reference.kind === "channel") {
    return (
      <button
        key={key}
        type="button"
        dir="auto"
        data-scope="message-markup"
        data-part="channel-mention"
        data-channel-id={reference.id}
        data-channel-type={reference.channelType}
        onClick={(event) => {
          event.preventDefault();
          if (reference.id !== undefined) environment.onOpenChannel?.(reference.id);
        }}
        className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-channel-mention"
      >
        {reference.id === undefined
          ? written
          : `#${environment.channelName?.(reference.id) ?? written.replace(/^#/u, "")}`}
      </button>
    );
  }
  // A member mention with a stable id names the member as they are called now and opens their
  // profile; a role shows its current name. Without an id, or with `named` false, the text
  // stays as it was written.
  const id = reference.named === false ? undefined : reference.id;
  const openMember = environment.onOpenMember;
  const memberName = reference.kind === "member" && id !== undefined ? environment.memberName?.(id) : undefined;
  // A button only where a profile can open (a timeline); elsewhere (a quote, a search or pinned
  // row that is itself pressable) the current name in a span, never a button inside a button.
  if (reference.kind === "member" && id !== undefined && openMember !== undefined) {
    const name = memberName;
    return (
      <button
        key={key}
        type="button"
        dir="auto"
        data-scope="message-markup"
        data-part="mention"
        data-member-id={id}
        onClick={(event) => {
          event.preventDefault();
          event.stopPropagation();
          openMember(id, event.currentTarget);
        }}
        className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-mention"
      >
        {name === undefined ? written : `@${name}`}
      </button>
    );
  }
  const roleName = reference.kind === "role" && id !== undefined ? environment.roleName?.(id) : undefined;
  const current = memberName ?? roleName;
  return (
    <span
      key={key}
      data-scope="message-markup"
      data-part="mention"
      className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-mention"
    >
      {current === undefined ? written : `@${current}`}
    </span>
  );
}

function renderText(
  text: string,
  environment: Environment,
  key: string,
  offset: Offset,
): ReactNode {
  const spans = text.length === 0 ? [] : textSpans(text, offset, environment);
  if (spans.length === 0) return <EmojiText text={text} />;
  const parts: ReactNode[] = [];
  let cursor = 0;
  spans.forEach((span, index) => {
    if (span.start > cursor) {
      parts.push(
        <EmojiText key={`${key}:text:${index}`} text={text.slice(cursor, span.start)} />,
      );
    }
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
      parts.push(renderReference(text, span, environment, `${key}:${index}`));
    }
    cursor = span.end;
  });
  if (cursor < text.length) {
    parts.push(<EmojiText key={`${key}:text:last`} text={text.slice(cursor)} />);
  }
  return parts;
}

function renderInline(
  nodes: readonly InlineNode[],
  environment: Environment,
  prefix: string,
  offset: Offset,
): ReactNode[] {
  return nodes.map((node, index) => {
    const key = `${prefix}.${index}`;
    switch (node.kind) {
      case "text": {
        const at = offset.value;
        offset.value += node.text.length;
        return <Fragment key={key}>{renderText(node.text, environment, key, { value: at })}</Fragment>;
      }
      case "code":
        offset.value += node.text.length;
        return (
          <code key={key} data-scope="message-markup" data-part="code" dir="ltr"
            className="hub-has-scope hub-scope-message-markup hub-has-part hub-part-code"
          >
            {node.text}
          </code>
        );
      case "link":
        offset.value += node.text.length;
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
        offset.value += node.text.length;
        return <Fragment key={key}>{environment.renderAtom?.(node) ?? node.text}</Fragment>;
      case "styled": {
        const children = renderInline(node.children, environment, key, offset);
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
  offset: Offset,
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
              {renderInline(block.children, environment, key, offset)}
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
            renderBlock(child, environment, `${key}.${index}`, null, offset),
          )}
        </blockquote>
      );
    case "code":
      offset.value += block.text.length;
      return <MarkupCodeBlock key={key} code={block.text} language={block.language} />;
  }
}

/** Inline nodes alone, for an owner that draws its own blocks. */
export function MarkupInline({ nodes, onOpenLink }: { nodes: readonly InlineNode[]; onOpenLink(link: LinkNode): void }) {
  return <>{renderInline(nodes, {
    mentions: null, references: [], onOpenChannel: undefined, channelName: undefined, memberName: undefined,
    onOpenMember: undefined, roleName: undefined, unknownChannelLabel: "", unknownChannelAccessibleLabel: "",
    onOpenLink, renderAtom: undefined,
  }, "0", { value: 0 })}</>;
}

export function MessageMarkup({
  document,
  mentions = null,
  references = [],
  onOpenChannel,
  channelName,
  memberName,
  onOpenMember,
  roleName,
  unknownChannelLabel = "#unknown-channel",
  unknownChannelAccessibleLabel = "A channel you can't see",
  onOpenLink,
  renderAtom,
  trailing = null,
}: MessageMarkupProps) {
  const environment: Environment = {
    mentions,
    references,
    onOpenChannel,
    channelName,
    memberName,
    onOpenMember,
    roleName,
    unknownChannelLabel,
    unknownChannelAccessibleLabel,
    onOpenLink,
    renderAtom,
  };
  const offset: Offset = { value: 0 };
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
          offset,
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
