import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ConversationMessageSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import { MessageTimeline } from "./MessageTimeline";

// Whether a composer takes replies for the conversation is the store's state, which a server
// render does not read: it is set here.
const composer = vi.hoisted(() => ({ takesReplies: true }));
vi.mock("../composer/replyStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../composer/replyStore")>()),
  useCanReply: () => composer.takesReplies,
}));

const ACCOUNT_ID = "a".repeat(64);
const PEER_ACCOUNT_ID = "b".repeat(64);
const BASE_MS = 1_700_000_000_000;

function fixture(overrides: Partial<ConversationMessageSnapshot> = {}): ConversationMessageSnapshot {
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

function render(
  newestFirst: readonly ConversationMessageSnapshot[],
  pending: readonly ConversationMessageSnapshot[] = [],
  locale: "en" | "tr" = "en",
): string {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <MessageTimeline
          scopeKey="scope-1"
          accountId={ACCOUNT_ID}
          selfName="Deniz"
          peer={{ accountId: PEER_ACCOUNT_ID, name: "Aiko Tanaka" }}
          messages={newestFirst}
          pending={pending}
          rowKeys={new Map()}
          nextBeforeSeq={null}
          readThroughSeq={null}
          olderStatus="idle"
          olderErrorCode={null}
          onLoadOlder={() => {}}
          onVisibleIncoming={() => {}}
          sendResponses={{}}
          activityItems={[]}
          onDeliveryChanged={() => {}}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("MessageTimeline Reply (test round 1, T20)", () => {
  beforeEach(() => {
    composer.takesReplies = true;
  });

  it("offers Reply in the toolbar of a message that arrived", () => {
    const html = render([fixture()]);
    expect(byRole(html, "toolbar", "Message actions")).not.toBeNull();
    expect(byRole(html, "button", "Reply")).not.toBeNull();
  });

  it("offers Reply on the reader's own message, and on a message of files alone", () => {
    expect(byRole(render([fixture({ direction: "outgoing" })]), "button", "Reply")).not.toBeNull();
    expect(byRole(render([fixture({ text: "" })]), "button", "Reply")).not.toBeNull();
  });

  it("offers no Reply where no composer takes replies", () => {
    composer.takesReplies = false;
    expect(byRole(render([fixture()]), "button", "Reply")).toBeNull();
  });

  it("offers no Reply on a send the queue still holds", () => {
    const html = render([], [fixture({ direction: "outgoing", deliveryId: "local-1" })]);
    expect(byRole(html, "button", "Reply")).toBeNull();
  });

  it("speaks Turkish", () => {
    expect(byRole(render([fixture()], [], "tr"), "button", "Yanıtla")).not.toBeNull();
  });
});
