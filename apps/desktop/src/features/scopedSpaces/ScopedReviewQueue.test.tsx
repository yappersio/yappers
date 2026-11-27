import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedHeldMessage } from "../../bridge/scopedWordFilterBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole, hasPart, textContent, parseMarkup } from "../../test/markup";
import {
  queueRows,
  ScopedReviewQueueView,
  type QueueRow,
  type ReviewQueueViewProps,
} from "./ScopedReviewQueue";

type Locale = "en" | "tr";

const DAY = 86_400_000;
const NOW = 1_800_000_000_000;
const ADA = "a".repeat(64);
const BEN = "b".repeat(64);
const GENERAL = "1".repeat(64);
const HIDDEN = "2".repeat(64);

function row(key: string, overrides: Partial<QueueRow> = {}): QueueRow {
  return {
    key,
    channelLabel: "#general",
    authorName: "Ada",
    authorId: ADA,
    body: `held ${key}`,
    createdAtMs: NOW - 1_000,
    entries: ["casino"],
    reasons: [],
    expiresAtMs: NOW + 6 * DAY + 3_600_000,
    canDelete: true,
    busy: null,
    ...overrides,
  };
}

function render(props: Partial<ReviewQueueViewProps> = {}, locale: Locale = "en"): string {
  const all: ReviewQueueViewProps = {
    phase: "ready",
    errorCode: null,
    rows: [],
    truncated: false,
    now: NOW,
    onApprove: () => undefined,
    onDelete: () => undefined,
    onApproveMany: () => undefined,
    onDeleteMany: () => undefined,
    onRefresh: () => undefined,
    ...props,
  };
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedReviewQueueView {...all} />
    </I18nProvider>,
  );
}

function rowCount(html: string): number {
  return html.split('data-part="row"').length - 1;
}

describe("the review queue before and beside its rows", () => {
  it("shows skeletons while the queue is read, named for assistive technology", () => {
    const html = render({ phase: "loading" });
    expect(byRole(html, "status", "Loading held messages")).not.toBeNull();
    expect(rowCount(html)).toBe(0);
    expect(html).not.toContain("Nothing is waiting for review.");
  });

  it("says the read failed in words, with a retry, beside the Refresh button", () => {
    const html = render({ phase: "error", errorCode: "scoped_storage_unavailable" });
    expect(html).toContain("Couldn&#x27;t load held messages");
    expect(html).toContain("Local storage is unavailable");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(byRole(html, "button", "Refresh")).not.toBeNull();
  });

  it("says an empty queue is empty", () => {
    const html = render();
    expect(html).toContain("Nothing is waiting for review.");
    expect(html).not.toContain("messages</span>");
    // The lead names who sees a held message and what a moderator can do.
    expect(html).toContain("visible only to the author and moderators");
  });

  it("says a full page may hide older messages", () => {
    expect(render({ rows: [row("1")], truncated: true })).toContain("Showing the newest 200.");
    expect(render({ rows: [row("1")] })).not.toContain("Showing the newest 200.");
    // An empty queue that is not read yet has nothing to truncate.
    expect(render({ phase: "loading", truncated: true })).not.toContain("Showing the newest 200.");
  });
});

describe("the rows of the queue", () => {
  it("names the author, the channel, the text, what matched and how long it waits", () => {
    const html = render({ rows: [row("1", { entries: ["casino", "salak*"] })] });
    const tree = parseMarkup(html);
    expect(textContent(tree)).toContain("Ada");
    expect(html).toContain("#general");
    expect(html).toContain("held 1");
    expect(html).toContain("Matched: casino, salak*");
    expect(html).toContain("6 days left");
    expect(html).toContain(`dateTime="${new Date(NOW - 1_000).toISOString()}"`);
  });

  it("names an AutoMod reason beside the words, and alone when no word matched", () => {
    const together = render({
      rows: [row("1", { entries: ["casino"], reasons: ["link", "rate"] })],
    });
    expect(together).toContain("Matched: casino");
    expect(together).toContain("Held for: links, message rate");
    const alone = render({ rows: [row("1", { entries: [], reasons: ["mentions", "repeat"] })] });
    expect(alone).toContain("Held for: mentions, repeated text");
    expect(alone).not.toContain("Matched:");
  });

  it("counts the messages that wait, in the title", () => {
    expect(render({ rows: [row("1")] })).toContain("1 message");
    const many = render({ rows: [row("1"), row("2"), row("3")] });
    expect(many).toContain("3 messages");
    expect(rowCount(many)).toBe(3);
  });

  it("offers Approve and Delete on every row, each naming the author for assistive technology", () => {
    const html = render({ rows: [row("1"), row("2", { authorName: "Ben" })] });
    expect(byRole(html, "button", "Approve the message from Ada")).not.toBeNull();
    expect(byRole(html, "button", "Delete the message from Ada")).not.toBeNull();
    expect(byRole(html, "button", "Approve the message from Ben")).not.toBeNull();
    expect(byRole(html, "button", "Delete the message from Ben")).not.toBeNull();
  });

  it("leaves Delete out of a row the reader may not delete, and keeps Approve", () => {
    const html = render({ rows: [row("1", { canDelete: false })] });
    expect(byRole(html, "button", "Approve the message from Ada")).not.toBeNull();
    expect(byRole(html, "button", "Delete the message from Ada")).toBeNull();
  });

  it("says a text this device cannot read yet cannot be read", () => {
    const html = render({ rows: [row("1", { body: null })] });
    expect(html).toContain("This message can&#x27;t be read on this device yet.");
  });

  it("drops a row whose time ran out, and the empty state returns with the last one", () => {
    const rows = [row("1"), row("2", { expiresAtMs: NOW }), row("3", { expiresAtMs: NOW - 1 })];
    const html = render({ rows });
    expect(rowCount(html)).toBe(1);
    expect(html).toContain("1 message");
    expect(html).not.toContain("held 2");
    const none = render({ rows: rows.slice(1) });
    expect(rowCount(none)).toBe(0);
    expect(none).toContain("Nothing is waiting for review.");
  });

  it("puts the row's unit where the time is short: hours, minutes, less than a minute", () => {
    expect(render({ rows: [row("1", { expiresAtMs: NOW + 5 * 3_600_000 })] })).toContain("5 hours left");
    expect(render({ rows: [row("1", { expiresAtMs: NOW + 90_000 })] })).toContain("1 minute left");
    expect(render({ rows: [row("1", { expiresAtMs: NOW + 5_000 })] })).toContain("Less than a minute left");
  });

  it("marks the row an action is out for and holds both of its buttons still", () => {
    const approving = render({ rows: [row("1", { busy: "approving" }), row("2")] });
    expect(approving).toContain('data-busy="approving"');
    expect(byRole(approving, "button", "Approve the message from Ada")?.attrs["aria-busy"]).toBe("true");
    // The other row is not held up.
    expect(countRole(approving, "button")).toBe(1 + 4);
    const deleting = render({ rows: [row("1", { busy: "deleting" })] });
    expect(deleting).toContain('data-busy="deleting"');
    expect(byRole(deleting, "button", "Delete the message from Ada")?.attrs["aria-busy"]).toBe("true");
    expect(byRole(deleting, "button", "Approve the message from Ada")?.attrs["aria-disabled"]).toBe("true");
    expect(hasPart(deleting, "review-queue", "row")).toBe(true);
  });
});

describe("the rows built from what the backend holds", () => {
  function held(overrides: Partial<ScopedHeldMessage["message"]> = {}, channelId = GENERAL): ScopedHeldMessage {
    return {
      channelId,
      message: {
        messageId: "m".repeat(64),
        createOperationId: "o".repeat(64),
        authorAccountId: ADA,
        authorDeviceId: "d".repeat(64),
        createdAtMs: NOW - 5_000,
        edited: false,
        content: { kind: "available", text: "buy casino now", attachments: [] },
        delivery: null,
        reactions: [],
        pinned: false,
        blockedAuthor: false,
        replyTo: null,
        review: { revisionOperationId: "r".repeat(64), entries: ["casino"], reasons: [], expiresAtMs: NOW + DAY },
        ...overrides,
      },
    };
  }

  const context = {
    accountId: BEN,
    channelNames: new Map([[GENERAL, "general"]]),
    nameOf: (accountId: string) => (accountId === ADA ? "Ada" : "Ben"),
    canDeleteOthers: false,
    text: enCatalog.wordFilter.section,
  };

  it("keys a row by the create operation, with the author's name and the channel's", () => {
    const [built] = queueRows([held()], {}, context);
    expect(built).toMatchObject({
      key: "o".repeat(64),
      channelLabel: "#general",
      authorId: ADA,
      authorName: "Ada",
      body: "buy casino now",
      entries: ["casino"],
      expiresAtMs: NOW + DAY,
      busy: null,
    });
  });

  it("names a channel the reader cannot see in words, not by its id", () => {
    const [built] = queueRows([held({}, HIDDEN)], {}, context);
    expect(built?.channelLabel).toBe("a channel you can't see");
    expect(built?.channelLabel).not.toContain(HIDDEN);
  });

  it("has no body for text this device cannot read yet", () => {
    const pending = held({ content: { kind: "keyPending" } });
    expect(queueRows([pending], {}, context)[0]?.body).toBeNull();
    expect(queueRows([held({ content: { kind: "deleted" } })], {}, context)[0]?.body).toBeNull();
  });

  it("lets a moderator delete only their own held messages, unless they may delete others'", () => {
    const own = held({ authorAccountId: BEN });
    const theirs = held();
    const plain = queueRows([own, theirs], {}, context);
    expect(plain.map((built) => built.canDelete)).toEqual([true, false]);
    const deleter = queueRows([own, theirs], {}, { ...context, canDeleteOthers: true });
    expect(deleter.map((built) => built.canDelete)).toEqual([true, true]);
  });

  it("carries the action out per row", () => {
    const [first, second] = queueRows(
      [held(), held({ createOperationId: "p".repeat(64) })],
      { ["p".repeat(64)]: "deleting" },
      context,
    );
    expect(first?.busy).toBeNull();
    expect(second?.busy).toBe("deleting");
  });

  it("is expired at once for a message that lost its review", () => {
    const [built] = queueRows([held({ review: null })], {}, context);
    expect(built).toMatchObject({ entries: [], expiresAtMs: 0 });
    expect(render({ rows: built === undefined ? [] : [built] })).toContain("Nothing is waiting for review.");
  });
});

describe("in Turkish", () => {
  it("speaks Turkish, with none of the English left", () => {
    const html = render({ rows: [row("1", { channelLabel: "#genel" })] }, "tr");
    expect(html).toContain("Bekleyen mesajlar");
    expect(html).toContain("T\u00fcm\u00fcn\u00fc se\u00e7");
    expect(html).toContain("1 mesaj");
    expect(html).toContain("E\u015fle\u015fen: casino");
    expect(html).toContain("6 g\u00fcn kald\u0131");
    expect(byRole(html, "button", "Ada ki\u015fisinin mesaj\u0131n\u0131 onayla")).not.toBeNull();
    expect(byRole(html, "button", "Ada ki\u015fisinin mesaj\u0131n\u0131 sil")).not.toBeNull();
    expect(byRole(html, "button", "Yenile")).not.toBeNull();
    expect(html).not.toContain("Approve");
    expect(html).not.toContain("Held messages");
    expect(render({}, "tr")).toContain("\u0130ncelemede bekleyen bir \u015fey yok.");
  });
});
