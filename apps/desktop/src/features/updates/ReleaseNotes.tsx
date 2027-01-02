// Draws release notes (`notesBlocks.ts`) as React elements, in the update window and in
// Settings. A link opens the way every link of the app does: after the reader confirmed it.

import { useMemo } from "react";

import type { InlineNode } from "../../shared/ui/composite/messageMarkup/markupTypes";
import { MarkupInline, MessageMarkup } from "../../shared/ui/composite/messageMarkup/MessageMarkup";
import type { LinkNode } from "../../shared/ui/composite/messageMarkup/markupText";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useLinkOpener } from "../messageBody/linkOpen";
import { parseReleaseNotes, type NotesList } from "./notesBlocks";

type OpenLink = (link: LinkNode) => void;

function Inline({ nodes, onOpenLink }: { nodes: readonly InlineNode[]; onOpenLink: OpenLink }) {
  return <MarkupInline nodes={nodes} onOpenLink={onOpenLink} />;
}

function List({ list, onOpenLink }: { list: NotesList; onOpenLink: OpenLink }) {
  const items = list.items.map((item, index) => (
    <li key={index} dir="auto">
      <Inline nodes={item.children} onOpenLink={onOpenLink} />
      {item.lists.map((nested, at) => <List key={at} list={nested} onOpenLink={onOpenLink} />)}
    </li>
  ));
  return list.ordered ? <ol start={list.start}>{items}</ol> : <ul>{items}</ul>;
}

export function ReleaseNotes({ notes }: { notes: string }) {
  // Before an account is open no site is trusted, so every link asks.
  const accountId = useCanonicalStore((state) => (
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId : ""
  ));
  const openLink = useLinkOpener(accountId);
  const blocks = useMemo(() => parseReleaseNotes(notes), [notes]);
  const onOpenLink: OpenLink = (link) => void openLink(link.href, link.text);
  return (
    <div className="hub-release-notes" data-type="body" data-selectable="">
      {blocks.map((block, index) => {
        if (block.kind === "heading") {
          return <h4 key={index} dir="auto" data-type="row-title"><Inline nodes={block.children} onOpenLink={onOpenLink} /></h4>;
        }
        if (block.kind === "list") return <List key={index} list={block} onOpenLink={onOpenLink} />;
        return <MessageMarkup key={index} document={block.document} onOpenLink={onOpenLink} />;
      })}
    </div>
  );
}
