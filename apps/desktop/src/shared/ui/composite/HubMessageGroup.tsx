// Message group (design-system 6.47): consecutive messages by one author.
// The avatar shows once, beside the header (author, role label when known,
// time); later rows keep an empty avatar column, their gutter, where the
// row's own time appears on hover. Author names keep their own casing and
// language (design-system 3.6).

import { useId, type ReactNode } from "react";

import { userTextLang } from "../../theme/userTextLang";
import { HubAvatar } from "../primitive/HubAvatar";

export interface MessageAuthor {
  name: string;
  /** The seed of the generated avatar (the account id). */
  seed: string;
  /** A user picture, when one exists. */
  image?: string | null;
  /** The author's first role label, when members and roles are loaded. */
  roleLabel?: string | null;
}

export interface HubMessageGroupProps {
  author: MessageAuthor;
  /** The first message's time. */
  time: { label: string; dateTime: string };
  /** The group holds the reader's own messages. */
  own?: boolean;
  /** `HubMessageRow`s. */
  children: ReactNode;
}

export function HubMessageGroup({ author, time, own = false, children }: HubMessageGroupProps) {
  const headerId = useId();
  return (
    <div
      role="group"
      aria-labelledby={headerId}
      data-scope="message-group"
      data-part="group"
      data-own={own ? "" : undefined}
    >
      <div data-scope="message-group" data-part="avatar">
        <HubAvatar name={author.name} seed={author.seed} image={author.image ?? null} size="xl" standalone={false} />
      </div>
      <div id={headerId} data-scope="message-group" data-part="header">
        <span
          data-scope="message-group"
          data-part="author"
          data-type="author"
          data-truncate=""
          lang={userTextLang(author.name)}
        >
          {author.name}
        </span>
        {author.roleLabel !== undefined && author.roleLabel !== null && (
          <span data-scope="message-group" data-part="role" data-type="badge" data-truncate="">
            {author.roleLabel}
          </span>
        )}
        <time data-scope="message-group" data-part="time" data-type="meta" dateTime={time.dateTime}>
          {time.label}
        </time>
      </div>
      <div data-scope="message-group" data-part="rows">
        {children}
      </div>
    </div>
  );
}
