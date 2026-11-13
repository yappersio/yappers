import type { HTMLAttributes, ReactNode } from "react";
import { useI18n } from "../i18n/I18nProvider";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import type { MessageAuthor } from "../shared/ui/composite/HubMessageGroup";
import "./MobileChatMessages.css";

/** Mobile group chrome; projection, grouping, row actions and virtualization stay shared. */
export function MobileChatGroup({ author, time, own, onOpenAuthor, menuProps, headerId, authorId, timeId, children }: {
  author: MessageAuthor; time: { label: string; dateTime: string }; own: boolean;
  onOpenAuthor?(anchor: HTMLElement): void;
  menuProps?: HTMLAttributes<HTMLElement>;
  headerId: string; authorId: string; timeId: string; children: ReactNode;
}) {
  const { messages } = useI18n();
  const avatar = <HubAvatar name={author.name} seed={author.seed} image={author.image ?? null} size="lg" standalone={false} />;
  return <div role="group" aria-labelledby={headerId} className="mobile-chat-group" data-scope="message-group" data-part="group" data-own={own || undefined}>
    <div className="mobile-chat-avatar">{onOpenAuthor ? <button type="button" aria-label={messages.messages.openProfile(author.name)}
      data-focus-origin="person-profile-trigger"
      onClick={(event) => onOpenAuthor(document.getElementById(authorId) ?? event.currentTarget)}
      {...menuProps}>{avatar}</button> : avatar}</div>
    <div id={headerId} className="mobile-chat-author-line">
      {onOpenAuthor ? <button id={authorId} type="button" onClick={(event) => onOpenAuthor(event.currentTarget)} {...menuProps} data-focus-origin="person-profile-trigger"
        className="mobile-chat-author" data-user-text="" style={{ color: author.color ?? undefined }}>{author.name}</button>
        : <span id={authorId} className="mobile-chat-author" data-user-text="" style={{ color: author.color ?? undefined }}>{author.name}</span>}
      {author.badge}
      {author.roleLabel && <span className="mobile-chat-role" data-user-text={author.roleIsUserText === true ? "" : undefined}>{author.roleLabel}</span>}
      <time id={timeId} className="mobile-chat-time" dateTime={time.dateTime}>{time.label}</time>
    </div>
    <div className="mobile-chat-rows">{children}</div>
  </div>;
}

/** A continuation is only message content: no repeated avatar/name or artificial touch-row gap. */
export function MobileChatRow({ children, time, timeId, ...props }: HTMLAttributes<HTMLElement> & {
  children: ReactNode; time?: { label: string; dateTime: string }; timeId?: string;
}) {
  return <article {...props} className={["mobile-chat-row", props.className].filter(Boolean).join(" ")}>
    {time && <time id={timeId} className="hub-visually-hidden" dateTime={time.dateTime}>{time.label}</time>}
    {children}
  </article>;
}
