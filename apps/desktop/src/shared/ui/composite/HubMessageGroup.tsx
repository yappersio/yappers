// Message group (design-system 6.47): consecutive messages by one author.
// The avatar shows once, beside the header (author, role label when known,
// time); later rows keep an empty avatar column, their gutter, where the
// row's own time appears on hover. Author names keep their own casing and
// language (design-system 3.6). The group hands its author and time element
// ids to its rows, which are named "author, time" from them.

import { createContext, useCallback, useId, useMemo, type HTMLAttributes, type ReactNode } from "react";

import { HubTooltip } from "../primitive/HubTooltip";
import { HubAvatar } from "../primitive/HubAvatar";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import { MobileMessageGroupBody } from "../../../mobile/MobileMessageGroupBody";
import { MobileChatGroup } from "../../../mobile/MobileChatMessages";

export interface MessageAuthor {
  name: string;
  /** The seed of the generated avatar (the account id). */
  seed: string;
  /** A user picture, when one exists. */
  image?: string | null;
  /** The author's first role label, when members and roles are loaded. */
  roleLabel?: string | null;
  /** The role label is a role the Space named (user text, drawn as typed), not a built-in role word. */
  roleIsUserText?: boolean;
  /** The colour the name is drawn in (a CSS colour already readable in the look); the look's own author colour without it. */
  color?: string | null;
  /** A mark drawn right after the name (a role badge). */
  badge?: ReactNode;
}

export interface HubMessageGroupProps {
  author: MessageAuthor;
  /** The first message's time. */
  time: { label: string; dateTime: string };
  /** The group holds the reader's own messages. */
  own?: boolean;
  /** Opens the author's profile: the name (and, for the pointer, the avatar) becomes its button. */
  onOpenAuthor?(): void;
  /**
   * Opens the author's member menu (0.0.1 test #98): a right click or a long press on the name or
   * the avatar, or the context-menu key on the name. `anchor` is the element focus returns to.
   */
  onAuthorMenu?(position: { x: number; y: number }, anchor: HTMLElement | null): void;
  /** `HubMessageRow`s. */
  children: ReactNode;
}

/** The ids a row names itself with: the group's author name and first-message time. */
export interface MessageGroupIds {
  authorId: string;
  timeId: string;
}

export const MessageGroupContext = createContext<MessageGroupIds | null>(null);

/** What an author's name or avatar takes to open its member menu; none without one. */
export function authorMenuProps(
  onAuthorMenu: HubMessageGroupProps["onAuthorMenu"],
): Pick<HTMLAttributes<HTMLElement>, "onContextMenu" | "onKeyDown"> {
  if (onAuthorMenu === undefined) return {};
  return {
    onContextMenu: (event) => {
      event.preventDefault();
      onAuthorMenu({ x: event.clientX, y: event.clientY }, null);
    },
    onKeyDown: (event) => {
      if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
      event.preventDefault();
      const rect = event.currentTarget.getBoundingClientRect();
      onAuthorMenu({ x: rect.left, y: rect.bottom }, event.currentTarget);
    },
  };
}

export function HubMessageGroup({
  author,
  time,
  own = false,
  onOpenAuthor,
  onAuthorMenu,
  children,
}: HubMessageGroupProps) {
  const menuProps = authorMenuProps(onAuthorMenu);
  const headerId = useId();
  const authorId = useId();
  const timeId = useId();
  const ids = useMemo(() => ({ authorId, timeId }), [authorId, timeId]);
  const lead = useCallback((group: HTMLElement | null) => { if (group !== null) measureLead(group); }, []);
  if (isMobileRuntime()) return <MobileChatGroup author={author} time={time} own={own} onOpenAuthor={onOpenAuthor} menuProps={menuProps}
    headerId={headerId} authorId={authorId} timeId={timeId}>
    <MessageGroupContext.Provider value={ids}><MobileMessageGroupBody>{children}</MobileMessageGroupBody></MessageGroupContext.Provider>
  </MobileChatGroup>;
  return (
    <div
      role="group"
      aria-labelledby={headerId}
      data-scope="message-group"
      data-part="group"
      data-own={own ? "" : undefined}
      ref={lead}
      onPointerEnter={(event) => measureLead(event.currentTarget)}
      onFocus={(event) => measureLead(event.currentTarget)}
      className="hub-has-scope hub-scope-message-group hub-has-part hub-part-group"
    >
      <div data-scope="message-group" data-part="avatar"
        className="hub-has-scope hub-scope-message-group hub-has-part hub-part-avatar"
      >
        {onOpenAuthor === undefined ? (
          <HubAvatar name={author.name} seed={author.seed} image={author.image ?? null} size="xl" standalone={false} />
        ) : (
          // The name is the keyboard's way in; the avatar is a second target for the pointer.
          <button type="button" tabIndex={-1} aria-hidden="true" onClick={onOpenAuthor} {...menuProps}
            data-scope="message-group" data-part="author-open" data-focus-origin="person-profile-trigger"
            className="hub-has-scope hub-scope-message-group hub-has-part hub-part-author-open"
          >
            <HubAvatar name={author.name} seed={author.seed} image={author.image ?? null} size="xl" standalone={false} />
          </button>
        )}
      </div>
      <div id={headerId} data-scope="message-group" data-part="header"
        className="hub-has-scope hub-scope-message-group hub-has-part hub-part-header"
      >
        {/* A long name ends in an ellipsis where it would push the role and time (#50); the full name
            shows on hover. */}
        <HubTooltip kind="truncation" content={author.name}>
        {onOpenAuthor === undefined ? (
          <span
            id={authorId}
            data-scope="message-group"
            data-part="author"
            data-type="author"
            data-truncate=""
            data-user-text=""
            style={author.color == null ? undefined : { color: author.color }}
            className="hub-has-scope hub-scope-message-group hub-has-part hub-part-author"
          >
            {author.name}
          </span>
        ) : (
          <button
            type="button"
            id={authorId}
            data-scope="message-group"
            data-part="author"
            data-type="author"
            data-truncate=""
            data-focus-origin="person-profile-trigger"
            data-user-text=""
            style={author.color == null ? undefined : { color: author.color }}
            onClick={onOpenAuthor}
            {...menuProps}
            className="hub-has-scope hub-scope-message-group hub-has-part hub-part-author"
          >
            {author.name}
          </button>
        )}
        </HubTooltip>
        {author.badge}
        {author.roleLabel !== undefined && author.roleLabel !== null && (
          <span data-scope="message-group" data-part="role" data-type="badge" data-truncate="" data-user-text={author.roleIsUserText === true ? "" : undefined}
            className="hub-has-scope hub-scope-message-group hub-has-part hub-part-role"
          >
            {author.roleLabel}
          </span>
        )}
        <time id={timeId} data-scope="message-group" data-part="time" data-type="meta" dateTime={time.dateTime}
          className="hub-has-scope hub-scope-message-group hub-has-part hub-part-time"
        >
          {time.label}
        </time>
      </div>
      <div data-scope="message-group" data-part="rows"
        className="hub-has-scope hub-scope-message-group hub-has-part hub-part-rows"
      >
        <MessageGroupContext.Provider value={ids}>{isMobileRuntime() ? <MobileMessageGroupBody>{children}</MobileMessageGroupBody> : children}</MessageGroupContext.Provider>
      </div>
    </div>
  );
}

/**
 * How far the group's first row starts below the group's top (`--hub-message-lead`): that row's
 * hover and highlight reach up over the header by it, so a message and its header light as one
 * band (test 0.0.1 #141). Read when the group mounts and again when the pointer or focus enters
 * it, never per frame.
 */
function measureLead(group: HTMLElement) {
  const first = group.querySelector<HTMLElement>(':scope > [data-part="rows"] > [data-part="row"]');
  if (first !== null) group.style.setProperty("--hub-message-lead", `${first.offsetTop}px`);
}
