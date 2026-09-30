import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type {
  ConversationMessageSnapshot,
  DmAttachmentSnapshot,
  PacketDeliveryResponse,
} from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole, hasPart } from "../../test/markup";

import { cancelOutcome } from "./DeliveryIndicator";
import { MessageTimeline } from "./MessageTimeline";

const ACCOUNT_ID = "a".repeat(64);
const PEER_ACCOUNT_ID = "b".repeat(64);
const BASE_MS = 1_700_000_000_000;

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
    replyTo: null,
    attachments: [],
    createdAtMs: BASE_MS,
    admittedAtMs: BASE_MS,
    ...overrides,
  };
}

function verified(deliveryId: string): PacketDeliveryResponse {
  return {
    revision: 1,
    snapshot: null,
    accountId: ACCOUNT_ID,
    peerAccountId: PEER_ACCOUNT_ID,
    deliveryId,
    packetId: `packet-${deliveryId}`,
    deliveryPath: "direct_receipt",
    receiptVerified: true,
    outboxPending: false,
    deliveryStateDegraded: false,
    snapshotRefreshFailed: false,
  };
}

/** Newest first, as the conversation store holds them. */
function render(
  newestFirst: readonly ConversationMessageSnapshot[],
  sendResponses: Record<string, PacketDeliveryResponse> = {},
) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <MessageTimeline
          scopeKey="scope-1"
          accountId={ACCOUNT_ID}
          selfName="Deniz"
          peer={{ accountId: PEER_ACCOUNT_ID, name: "Aiko Tanaka" }}
          messages={newestFirst}
          pending={[]}
          rowKeys={new Map()}
          nextBeforeSeq={null}
          readThroughSeq={null}
          olderStatus="idle"
          olderErrorCode={null}
          onLoadOlder={() => {}}
          onVisibleIncoming={() => {}}
          sendResponses={sendResponses}
          activityItems={[]}
          onDeliveryChanged={() => {}}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

function bodies(html: string): string[] {
  return [...html.matchAll(/data-part="body"[^>]*>([^<]*)</g)].map((match) => match[1]);
}

// MVP plan section 2.4, DM timeline item: a message whose trimmed text is
// exactly one recognized Space link renders as a compact Join card instead
// of the raw link text; everything else renders as its text.
describe("MessageTimeline Space-invitation card", () => {
  const inviteLink = `hubinvite1:${"A".repeat(20)}`;
  const joinLink = `hubjoin1:${"B".repeat(20)}`;

  it("renders a raw invite link as a compact card, not the raw text", () => {
    const html = render([fixture({ text: inviteLink })]);
    expect(html).toContain("Space invitation");
    expect(html).toContain("Personal invite link");
    expect(byRole(html, "button", "Join")).not.toBeNull();
    expect(bodies(html)).not.toContain(inviteLink);
  });

  it("renders a raw join link as a compact card labeled as a join link", () => {
    const html = render([fixture({ text: joinLink })]);
    expect(html).toContain("Space invitation");
    expect(html).toContain("Space join link");
    expect(bodies(html)).not.toContain(joinLink);
  });

  it("renders the iroh-hub://spaces/join deep-link form as the same card", () => {
    const html = render([fixture({ text: `iroh-hub://spaces/join?link=${inviteLink}` })]);
    expect(html).toContain("Space invitation");
    expect(html).toContain("Personal invite link");
  });

  it("renders ordinary text, and a link inside a longer message, as text", () => {
    const html = render([
      fixture({ deliveryId: "d2", archiveSeq: "2", text: `come join: ${inviteLink}` }),
      fixture({ deliveryId: "d1", archiveSeq: "1", text: "hello there" }),
    ]);
    expect(bodies(html)).toEqual(["hello there", `come join: ${inviteLink}`]);
    expect(html).not.toContain("Space invitation");
  });
});

describe("MessageTimeline groups and ticks", () => {
  it("groups one author's messages within five minutes under one header", () => {
    const html = render([
      fixture({ deliveryId: "d3", archiveSeq: "3", direction: "outgoing", createdAtMs: BASE_MS + 120_000 }),
      fixture({ deliveryId: "d2", archiveSeq: "2", createdAtMs: BASE_MS + 60_000 }),
      fixture({ deliveryId: "d1", archiveSeq: "1", createdAtMs: BASE_MS }),
    ]);
    expect(countRole(html, "group")).toBe(2);
    expect(countRole(html, "article")).toBe(3);
    expect(html).toContain("Aiko Tanaka");
    expect(html).toContain("Deniz");
  });

  it("shows Delivered only with a verified receipt, and no tick on their messages", () => {
    const html = render(
      [
        fixture({ deliveryId: "mine", archiveSeq: "2", direction: "outgoing" }),
        fixture({ deliveryId: "theirs", archiveSeq: "1" }),
      ],
      { mine: verified("mine") },
    );
    expect(byRole(html, "img", "Delivered")).not.toBeNull();
    expect(html.match(/data-scope="delivery-tick" data-part="root"/g)).toHaveLength(1);
  });

  it("shows no tick on an own message the projection knows nothing about", () => {
    const html = render([fixture({ deliveryId: "mine", direction: "outgoing" })]);
    expect(hasPart(html, "delivery-tick", "root")).toBe(false);
  });

  it("keeps the New messages divider at full strength for the visit", () => {
    const html = render([
      fixture({ deliveryId: "new", archiveSeq: "2", createdAtMs: BASE_MS + 600_000 }),
      fixture({ deliveryId: "old", archiveSeq: "1" }),
    ]);
    const divider = html.match(/<[^>]*data-part="new-divider"[^>]*>/)?.[0];
    expect(divider).toBeDefined();
    expect(divider).toContain('aria-label="New messages"');
    expect(divider).not.toContain("data-read");
  });

  it("opens with the conversation's start once no older page is left", () => {
    const html = render([fixture()]);
    expect(hasPart(html, "messages-start", "root")).toBe(true);
    expect(html).toContain("This is the start of your conversation on this device.");
  });
});

// Test round 1, T29h: the files a DM carries are a card each under its text.
describe("MessageTimeline files", () => {
  const file = (name: string, state: DmAttachmentSnapshot["state"], index: number): DmAttachmentSnapshot => ({
    contentId: String(index).repeat(64),
    fileName: name,
    mediaType: name.endsWith(".png") ? "image/png" : "application/pdf",
    plaintextBytes: 2_000 * (index + 1),
    state,
    failure: state === "failed" ? "dm_attachment_sender_unreachable" : null,
  });

  it("renders a card per file under the text, each in its own state", () => {
    const html = render([
      fixture({
        text: "the report and a photo",
        attachments: [file("report.pdf", "available", 1), file("photo.png", "not_downloaded", 2)],
      }),
    ]);
    expect(bodies(html)).toEqual(["the report and a photo"]);
    expect(countRole(html, "group")).toBe(3);
    expect(html).toContain("report.pdf");
    expect(html).toContain("photo.png");
    expect(html).toContain('data-attachment-state="available"');
    expect(html).toContain('data-attachment-state="not_downloaded"');
    expect(byRole(html, "button", "Save\u{2026}")).not.toBeNull();
    expect(byRole(html, "button", "Download")).not.toBeNull();
  });

  it("shows only the cards for a message that is files alone", () => {
    const html = render([fixture({ text: "", attachments: [file("report.pdf", "failed", 1)] })]);
    expect(bodies(html)).toEqual([]);
    expect(html).toContain("The sender&#x27;s device is offline; try again later.");
    expect(byRole(html, "button", "Try again")).not.toBeNull();
  });

  it("gives a message without files no cards", () => {
    const html = render([fixture({ text: "hello" })]);
    expect(html).not.toContain('data-scope="space-attachment"');
  });
});

describe("cancelOutcome", () => {
  const base = { revision: 1, attempted: 0, delivered: 0, deferred: 0 };

  it("reports a clean cancel", () => {
    expect(cancelOutcome({ ...base, state: "cancelled", mailboxDelete: "deleted" })).toBe("cancelled");
    expect(cancelOutcome({ ...base, state: "cancelled", mailboxDelete: "not_queued" })).toBe(
      "cancelled",
    );
  });

  it("reports a mailbox copy that could not be withdrawn", () => {
    expect(cancelOutcome({ ...base, state: "cancelled", mailboxDelete: "failed" })).toBe(
      "cancelled-mailbox-kept",
    );
  });

  it("reports that nothing was cancelled", () => {
    expect(cancelOutcome({ ...base, state: null, mailboxDelete: null })).toBe("nothing");
  });
});
