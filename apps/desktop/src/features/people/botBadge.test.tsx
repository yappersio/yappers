// The BOT badge (docs/design/bot-accounts.md) on every surface that names an automated account:
// message headers (desktop and mobile), the mention picker, the profile card (desktop and
// mobile) and the DM header; and "N bots" in a Space's member list header. The member list rows
// are in ScopedMemberPanel.test.tsx. The phone's DM header draws in a portal a static render
// does not reach; it takes the same badge through its `badge` prop.

import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { MobileChatGroup } from "../../mobile/MobileChatMessages";
import { MobilePublicProfile } from "../../mobile/MobilePersonCard";
import { HubMessageGroup } from "../../shared/ui/composite/HubMessageGroup";
import { parseMarkup, textContent } from "../../test/markup";
import { MentionSuggestionList } from "../composer/MentionSuggestionList";
import { mentionCandidates } from "../composer/mentionModel";
import { ConversationHeader } from "../messages/ConversationHeader";
import { ProfileSummary } from "../profile/ProfileSummary";
import { ScopedBotsCount } from "../scopedSpaces/ScopedBotsCount";
import {
  authorFactsFor,
  publishAuthorFacts,
  releaseAuthorFacts,
  type AuthorFacts,
} from "../scopedSpaces/scopedAuthorFacts";

import { botsOfLists, isBotAccount } from "./automatedAccounts";
import { BotBadge } from "./BotBadge";

const BOT = "b".repeat(64);
const PERSON = "c".repeat(64);
const READER = "a".repeat(64);
const BADGE = 'data-scope="bot-badge"';

function en(node: ReactNode, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        {node}
      </I18nProvider>
    </MemoryRouter>,
  );
}

function member(accountId: string, displayName: string, automated: boolean): ScopedSpaceMember {
  return {
    accountId,
    isOwner: false,
    isLocal: accountId === READER,
    displayName,
    membershipOperationId: "e".repeat(64),
    isAdmin: false,
    roleIds: [],
    hasAvatar: false,
    photoHash: null,
    profileRevision: 1,
    automated,
  };
}

function contact(automated: boolean): ContactSnapshot {
  return {
    accountId: BOT,
    state: "accepted",
    requestId: null,
    profile: {
      displayName: "Helper",
      about: null,
      status: null,
      hasAvatar: false,
      photoHash: null,
      banner: null,
      automated,
      revision: 1,
    },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  };
}

describe("the BOT badge", () => {
  it("shows BOT and reads as bot with the name", () => {
    const html = en(<BotBadge />);
    expect(html).toContain(BADGE);
    expect(html).toContain(">BOT<");
    expect(textContent(parseMarkup(html))).toContain("Bot");
  });

  it("speaks Turkish", () => {
    expect(en(<BotBadge />, "tr")).toContain(">BOT<");
  });
});

describe("who is a bot", () => {
  it("is whom a member list or the contact's card marks", () => {
    const bots = botsOfLists([[member(BOT, "Helper", true), member(PERSON, "Ada", false)]]);
    expect([...bots]).toEqual([BOT]);
    expect(isBotAccount(BOT, null, bots)).toBe(true);
    expect(isBotAccount(PERSON, null, bots)).toBe(false);
    expect(isBotAccount(BOT, contact(true), new Set())).toBe(true);
    expect(isBotAccount(BOT, contact(false), new Set())).toBe(false);
  });
});

describe("a message header", () => {
  const time = { label: "10:00", dateTime: new Date(0).toISOString() };

  it("draws the badge after a bot author's name, on desktop and on a phone", () => {
    const desktop = en(
      <HubMessageGroup author={{ name: "Helper", seed: BOT, badge: <BotBadge /> }} time={time}>
        <span />
      </HubMessageGroup>,
    );
    expect(desktop).toContain(BADGE);
    expect(desktop.indexOf(">Helper<")).toBeLessThan(desktop.indexOf(BADGE));
    const phone = en(
      <MobileChatGroup author={{ name: "Helper", seed: BOT, badge: <BotBadge /> }} time={time} own={false}
        headerId="h" authorId="a" timeId="t">
        <span />
      </MobileChatGroup>,
    );
    expect(phone).toContain(BADGE);
  });

  it("republishes an author whose bot flag changed", () => {
    const owner = {};
    const facts = (bot: boolean): AuthorFacts => ({
      name: "Helper", roleLabel: null, roleIsUserText: false, color: undefined, badge: null,
      copiedName: null, sameNameMember: false, bot,
    });
    publishAuthorFacts("s".repeat(64), owner, [[BOT, facts(false)]]);
    publishAuthorFacts("s".repeat(64), owner, [[BOT, facts(true)]]);
    expect(authorFactsFor("s".repeat(64), BOT)?.bot).toBe(true);
    releaseAuthorFacts(owner);
  });
});

describe("the mention picker", () => {
  it("marks a bot's row and no one else's", () => {
    const naming = {
      localAccountId: READER, localName: null, youLabel: "You", contacts: [],
      memberNames: new Map([[BOT, "Helper"], [PERSON, "Ada"]]),
    };
    const items = mentionCandidates(
      [member(BOT, "Helper", true), member(PERSON, "Ada", false)], naming, null,
    );
    expect(items.map((item) => [item.name, item.bot])).toEqual([["Helper", true], ["Ada", false]]);
    const html = en(
      <MentionSuggestionList anchor={null} open items={items} query="" activeIndex={0} listId="m"
        onHover={() => undefined} onPick={() => undefined} onDismiss={() => undefined} portal={false} />,
    );
    const rows = html.split('role="option"').slice(1);
    expect(rows).toHaveLength(2);
    expect(rows[0]).toContain(BADGE);
    expect(rows[1]).not.toContain(BADGE);
  });
});

describe("a profile card", () => {
  it("draws the badge in the name's heading for a bot only", () => {
    const card = (bot: boolean) => en(
      <ProfileSummary scope="person-card" accountId={BOT} name="Helper" status={null} about={null}
        aboutLabel="About" banner={null} bot={bot} />,
    );
    const heading = (html: string) => html.slice(html.indexOf("<h3"), html.indexOf("</h3>"));
    expect(heading(card(true))).toContain(BADGE);
    expect(card(false)).not.toContain(BADGE);
  });

  it("does so on a phone too", () => {
    const html = en(
      <MobilePublicProfile accountId={BOT} name="Helper" status={null} about={null} banner={null}
        presence={null} bot />,
    );
    expect(html.slice(html.indexOf("<h3"), html.indexOf("</h3>"))).toContain(BADGE);
  });
});

describe("the DM header", () => {
  const header = (automated: boolean) => en(
    <ConversationHeader accountId={READER} contact={contact(automated)} sharedOpen={false}
      onShowProfile={() => undefined} onToggleShared={() => undefined} headingRef={null} />,
  );

  it("marks a bot friend by its name", () => {
    const html = header(true);
    expect(html).toContain(BADGE);
    expect(html.indexOf(">Helper<")).toBeLessThan(html.indexOf(BADGE));
    expect(header(false)).not.toContain(BADGE);
  });
});

describe("a Space's member list header", () => {
  it("says how many bots are present, and nothing without one", () => {
    expect(en(<ScopedBotsCount count={2} />)).toContain("2 bots");
    expect(en(<ScopedBotsCount count={1} />)).toContain("1 bot");
    expect(en(<ScopedBotsCount count={0} />)).toBe("");
    expect(en(<ScopedBotsCount count={3} />, "tr")).toContain("3 bot");
  });
});
