import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ConversationMessageSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";

import { MessageTimeline } from "./MessageTimeline";

const ACCOUNT_ID = "a".repeat(64);
const PEER_ACCOUNT_ID = "b".repeat(64);

function fixture(
  overrides: Partial<ConversationMessageSnapshot> = {},
): ConversationMessageSnapshot {
  return {
    archiveSeq: "1",
    deliveryId: "delivery-1",
    packetId: "packet-1",
    peerAccountId: PEER_ACCOUNT_ID,
    direction: "incoming",
    text: "hello",
    createdAtMs: 1_700_000_000_000,
    admittedAtMs: 1_700_000_000_000,
    ...overrides,
  };
}

function render(messages: readonly ConversationMessageSnapshot[]) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <MessageTimeline
          scopeKey="scope-1"
          accountId={ACCOUNT_ID}
          messages={messages}
          nextBeforeSeq={null}
          readThroughSeq={null}
          olderStatus="idle"
          olderErrorCode={null}
          onLoadOlder={() => Promise.resolve()}
          onVisibleIncoming={() => {}}
          sendResponses={{}}
          activityItems={[]}
          onRetryRequested={() => {}}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

// MVP plan section 2.4, DM timeline item: a message whose trimmed text is
// exactly one recognized Space link renders as a compact Join card instead
// of the raw link text; everything else renders exactly as before.
describe("MessageTimeline Space-invitation card", () => {
  const inviteLink = `hubinvite1:${"A".repeat(20)}`;
  const joinLink = `hubjoin1:${"B".repeat(20)}`;

  it("renders a raw invite link as a compact card, not the raw text", () => {
    const html = render([fixture({ text: inviteLink })]);
    expect(html).toContain("Space invitation");
    expect(html).toContain("Personal invite link");
    expect(html).toContain(">Join<");
    expect(html).not.toContain(`<p>${inviteLink}</p>`);
  });

  it("renders a raw join link as a compact card labeled as a join link", () => {
    const html = render([fixture({ text: joinLink })]);
    expect(html).toContain("Space invitation");
    expect(html).toContain("Space join link");
    expect(html).not.toContain(`<p>${joinLink}</p>`);
  });

  it("renders the iroh-hub://spaces/join deep-link form as the same card", () => {
    const html = render([
      fixture({ text: `iroh-hub://spaces/join?link=${inviteLink}` }),
    ]);
    expect(html).toContain("Space invitation");
    expect(html).toContain("Personal invite link");
  });

  it("renders ordinary text, and a link inside a longer message, exactly as before", () => {
    const html = render([
      fixture({ deliveryId: "d1", archiveSeq: "1", text: "hello there" }),
      fixture({
        deliveryId: "d2",
        archiveSeq: "2",
        text: `come join: ${inviteLink}`,
      }),
    ]);
    expect(html).toContain("<p>hello there</p>");
    expect(html).toContain(`<p>come join: ${inviteLink}</p>`);
    expect(html).not.toContain("Space invitation");
  });
});
