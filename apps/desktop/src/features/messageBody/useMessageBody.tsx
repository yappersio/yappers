// A message's text as its row draws it (test round 1, wave 4): the markup, the addresses that ask
// before they open, the mention pills, and under the text the Space invitation cards and the link
// embeds. Both rows (a Space's and a conversation's) take their `HubMessageRow` content from here,
// so the two draw a message alike. The row is given:
//  - `text`: the plain text, or null for a message that is nothing but one Space link, which the
//    card stands for (the link is thousands of letters and says nothing the card does not);
//  - `body`: the text as React nodes, given what follows its last line;
//  - `embeds`: the cards and embeds, or nothing;
//  - `mentionsReader`: the text mentions the reader by a name the reader has.
// Everything is memoised on the text, so a row re-renders without reading its message again. A
// `plain` text (a newcomer's on probation, 6e E3) is drawn as it is: no links, cards or embeds,
// and no mention of the reader.

import { useMemo, type ReactNode } from "react";

import { mentionsAny } from "../../app/notifications/mentions";
import { MessageMarkup } from "../../shared/ui/composite/messageMarkup/MessageMarkup";
import { collectLinks, isOnlyAtom } from "../../shared/ui/composite/messageMarkup/markupText";
import type { MessageTextReference } from "../../shared/ui/composite/messageMarkup/messageReferences";
import { useI18n } from "../../i18n/I18nProvider";

import { planEmbeds } from "./embedModel";
import { LinkEmbed } from "./LinkEmbed";
import { useLinkOpener } from "./linkOpen";
import { usePreviewsEnabled } from "./linkPreviewsSettingsStore";
import { useChannelMentionEnvironment, useMentionEnvironment } from "./mentionEnvironment";
import { SpaceInviteCard } from "./SpaceInviteCard";
import { SpaceLinkChip } from "./SpaceLinkChip";
import { inviteCardLinks, messageMarkup, SPACE_LINK_TAG } from "./spaceLinks";

export interface MessageBodyParts {
  text: string | null;
  body: ((trailing: ReactNode) => ReactNode) | undefined;
  embeds: ReactNode | undefined;
  mentionsReader: boolean;
}

/**
 * `text` is the message's text (null for a message that has none); `accountId` is the reader's;
 * `plain` draws the text with no markup (see the module doc). `inviteSender` is who sent a direct
 * message the reader received: a friend's Space invitation loads its preview by itself.
 */
export function useMessageBody(
  text: string | null,
  accountId: string,
  plain = false,
  references: readonly MessageTextReference[] = [],
  inviteSender: string | null = null,
): MessageBodyParts {
  const openLink = useLinkOpener(accountId);
  const { directory, selfNames, memberName, openMember, roleName } = useMentionEnvironment();
  const channels = useChannelMentionEnvironment();
  const previews = usePreviewsEnabled();
  const { messages } = useI18n();
  const document = useMemo(
    () => (text === null || plain ? [] : messageMarkup.parse(text)),
    [plain, text],
  );
  const alone = useMemo(() => isOnlyAtom(document, SPACE_LINK_TAG), [document]);
  const invites = useMemo(() => inviteCardLinks(document), [document]);
  const plans = useMemo(
    () => planEmbeds(collectLinks(document)).filter(
      (plan) => previews || (plan.kind !== "image" && plan.kind !== "link"),
    ),
    [document, previews],
  );
  const mentionsReader = useMemo(
    () => !plain && text !== null && selfNames.length > 0 && mentionsAny(text, selfNames),
    [plain, selfNames, text],
  );

  const body = useMemo(() => {
    if (text === null) return undefined;
    if (plain) {
      return (trailing: ReactNode) => (
        <>
          {text}
          {trailing}
        </>
      );
    }
    if (alone) return undefined;
    const mentions = directory.longest === 0 ? null : directory;
    return (trailing: ReactNode) => (
      <MessageMarkup
        document={document}
        mentions={mentions}
        references={references}
        unknownChannelLabel={messages.messageBody.unknownChannelChip}
        unknownChannelAccessibleLabel={messages.messageBody.unknownChannelLabel}
        onOpenChannel={channels.open}
        channelName={channels.name}
        memberName={memberName}
        onOpenMember={openMember}
        roleName={roleName}
        onOpenLink={(link) => void openLink(link.href, link.text)}
        renderAtom={(atom) => <SpaceLinkChip atom={atom} />}
        trailing={trailing}
      />
    );
  }, [alone, channels, directory, document, memberName, messages.messageBody, openLink, openMember, plain, references, roleName, text]);

  const embeds = useMemo(
    () =>
      invites.length + plans.length === 0 ? undefined : (
        <>
          {invites.map((invite) => (
            <SpaceInviteCard key={invite.link} accountId={accountId} invite={invite} sender={inviteSender} />
          ))}
          {plans.map((plan) => (
            <LinkEmbed key={plan.href} plan={plan} onOpenLink={(href) => void openLink(href)} />
          ))}
        </>
      ),
    [accountId, invites, inviteSender, openLink, plans],
  );

  return { text: alone ? null : text, body, embeds, mentionsReader };
}
