import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";
import { MentionEnvironmentProvider } from "../messageBody/mentionEnvironment";
import { SpaceReplyJumpProvider } from "../messageBody/replyJump";

import { ScopedMessageRow, type ScopedMessageRowProps } from "./ScopedMessageRow";
import { scopedTimeFormat } from "./scopedTimelineAdapter";

// The note a message held for review wears in the timeline (test round 1, T34b), seen through the
// row: only a message with a review carries it, and the row says who is reading it.

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const LOCAL_ACCOUNT_ID = "c".repeat(64);
const AUTHOR_ACCOUNT_ID = "d".repeat(64);
// A little over seven days, so the note reads "7 days left" whatever the test's own clock does.
const FAR_FUTURE = Date.now() + 7 * 86_400_000 + 3_600_000;

function message(overrides: Partial<ScopedMessage> = {}): ScopedMessage {
  return {
    messageId: "m".repeat(64),
    createOperationId: "o".repeat(64),
    authorAccountId: AUTHOR_ACCOUNT_ID,
    authorDeviceId: "e".repeat(64),
    createdAtMs: 1_700_000_000_000,
    edited: false,
    content: { kind: "available", text: "buy casino now", attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
    ...overrides,
  };
}

function held(overrides: Partial<ScopedMessage> = {}): ScopedMessage {
  return message({
    review: { revisionOperationId: "r".repeat(64), entries: ["casino"], reasons: [], expiresAtMs: FAR_FUTURE },
    ...overrides,
  });
}

function render(props: Partial<ScopedMessageRowProps> = {}, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <MentionEnvironmentProvider names={[]} selfNames={[]}>
          <SpaceReplyJumpProvider value={null}>
            <ScopedMessageRow
              spaceId={SPACE_ID}
              channelId={CHANNEL_ID}
              channelName="general"
              message={message()}
              localAccountId={LOCAL_ACCOUNT_ID}
              timeFormat={scopedTimeFormat("en")}
              editing={false}
              highlighted={false}
              canDeleteOthers={false}
              canPin={false}
              canReact={false}
              naming={{
                localAccountId: LOCAL_ACCOUNT_ID,
                localName: null,
                youLabel: "You",
                contacts: [],
                memberNames: new Map(),
              }}
              onEdit={() => {}}
              {...props}
            />
          </SpaceReplyJumpProvider>
        </MentionEnvironmentProvider>
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("a message held for review, in the timeline", () => {
  it("wears no note and no mark when the message is not held", () => {
    const html = render();
    expect(hasPart(html, "review-note", "root")).toBe(false);
    expect(html).not.toContain("data-review");
    expect(html).not.toContain("Waiting for review");
  });

  it("wears the note and marks the row when the message is held, its text still shown", () => {
    const html = render({ message: held() });
    expect(hasPart(html, "review-note", "root")).toBe(true);
    expect(html).toContain("data-review");
    expect(html).toContain("buy casino now");
    expect(html).toContain("Waiting for review");
    expect(html).toContain("Matched: casino");
    expect(html).toContain("7 days left");
  });

  it("tells a moderator reading someone else's message that only its author and moderators see it", () => {
    const html = render({ message: held() });
    expect(html).toContain('data-role="moderator"');
    expect(html).toContain("Only its author and moderators can see it until one approves it.");
  });

  it("tells the author, reading their own message, that only they and moderators see it", () => {
    const html = render({ message: held({ authorAccountId: LOCAL_ACCOUNT_ID }) });
    expect(html).toContain('data-role="author"');
    expect(html).toContain("Only you and moderators can see it until one approves it.");
  });

  it("offers Approve and Delete only once the Space list says the reader moderates", () => {
    // A server render sees no Space list: the note reads, and offers nothing to press.
    const html = render({ message: held(), canDeleteOthers: true });
    expect(hasPart(html, "review-note", "root")).toBe(true);
    expect(hasPart(html, "review-note", "actions")).toBe(false);
    expect(byRole(html, "button", "Approve")).toBeNull();
  });

  it("does not note a message that was deleted while it waited", () => {
    const html = render({ message: held({ content: { kind: "deleted" } }) });
    expect(hasPart(html, "review-note", "root")).toBe(false);
  });

  it("speaks Turkish", () => {
    const html = render({ message: held() }, "tr");
    expect(html).toContain("\u0130ncelemede bekliyor");
    expect(html).toContain("E\u015fle\u015fen: casino");
    expect(html).not.toContain("Waiting for review");
  });
});
