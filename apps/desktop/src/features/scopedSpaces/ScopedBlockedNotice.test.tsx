import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole, hasPart, parseMarkup, textContent } from "../../test/markup";

import {
  ScopedBlockedBar,
  ScopedBlockedRun,
  ScopedVoiceBlockedTag,
  createRevealedStore,
} from "./ScopedBlockedNotice";
import { ScopedChannelTimeline, type ScopedChannelTimelineProps } from "./ScopedChannelTimeline";
import { ScopedSearchResultRow } from "./ScopedSearchResultRow";
import { ScopedVoiceParticipantRow } from "./ScopedVoiceChannelItem";
import { ScopedVoiceListRow, ScopedVoiceTile } from "./ScopedVoiceTile";
import { groupScopedMessages, scopedBlockedAuthors } from "./scopedTimelineAdapter";
import { voiceTiles } from "./voiceStageModel";

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const LOCAL = "c".repeat(64);
const PEER = "d".repeat(64);
const BLOCKED = "f".repeat(64);
const BASE = new Date(2026, 8, 25, 12, 0).getTime();
const MINUTE = 60_000;

function render(node: ReactElement, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        {node}
      </I18nProvider>
    </MemoryRouter>,
  );
}

const BLOCKED_CONTACT: ContactSnapshot = {
  accountId: BLOCKED,
  state: "blocked",
  requestId: null,
  profile: null,
  canAccept: false,
  canIgnore: false,
  canBlock: false,
};

function message(id: string, author: string, atMs: number, blockedAuthor = false): ScopedMessage {
  return {
    messageId: id,
    createOperationId: `op-${id}`,
    authorAccountId: author,
    authorDeviceId: "e".repeat(64),
    createdAtMs: atMs,
    edited: false,
    content: { kind: "available", text: `text of ${id}`, attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor,
    replyTo: null,
  };
}

describe("ScopedBlockedBar", () => {
  it("collapses to one line with Show, described by what it stands for", () => {
    const html = render(<ScopedBlockedBar count={1} shown={false} onToggle={() => {}} />);
    const show = byRole(html, "button", "Show");
    expect(show).not.toBeNull();
    expect(show?.attrs["aria-expanded"]).toBe("false");
    expect(show?.attrs["aria-controls"]).toBeUndefined();
    expect(textContent(parseMarkup(html))).toContain("1 message from someone you blocked");
    expect(hasPart(html, "blocked-messages", "bar")).toBe(true);
  });

  it("counts a group of messages and turns into Hide while they show", () => {
    const html = render(<ScopedBlockedBar count={3} shown controls="run-body" onToggle={() => {}} />);
    const hide = byRole(html, "button", "Hide");
    expect(hide?.attrs["aria-expanded"]).toBe("true");
    expect(hide?.attrs["aria-controls"]).toBe("run-body");
    expect(textContent(parseMarkup(html))).toContain("3 messages from someone you blocked");
  });

  it("speaks Turkish", () => {
    const html = render(<ScopedBlockedBar count={2} shown={false} onToggle={() => {}} />, "tr");
    expect(byRole(html, "button", "G\u00f6ster")).not.toBeNull();
    expect(textContent(parseMarkup(html))).toContain("Engelledi\u011fin birinden 2 mesaj");
  });
});

describe("the channel timeline's blocked runs", () => {
  function timeline(overrides: Partial<ScopedChannelTimelineProps> = {}): string {
    return render(
      <ScopedChannelTimeline
        spaceId={SPACE_ID}
        channelId={CHANNEL_ID}
        channelName="general"
        localAccountId={LOCAL}
        localName={null}
        contacts={[BLOCKED_CONTACT]}
        ownerAccountId={null}
        members={null}
        roles={null}
        canDeleteOthers={false}
        canPin={false}
        canReact={false}
        messages={[
          message("m4", PEER, BASE + 3 * MINUTE),
          message("m3", BLOCKED, BASE + 2 * MINUTE, true),
          message("m2", BLOCKED, BASE + MINUTE, true),
          message("m1", PEER, BASE),
        ]}
        pending={[]}
        rowKeys={new Map()}
        hasOlder={false}
        olderStatus="idle"
        onLoadOlder={() => {}}
        onReachNewest={() => {}}
        head={null}
        newDividerId={null}
        dividerRead={false}
        editingId={null}
        onEdit={() => {}}
        highlightId={null}
        onHighlightEnd={() => {}}
        {...overrides}
      />,
    );
  }

  it("stands one collapsed row in for consecutive blocked messages, and shows nothing of them", () => {
    const html = timeline();
    expect(countRole(html, "listitem")).toBe(3);
    expect(textContent(parseMarkup(html))).toContain("2 messages from someone you blocked");
    expect(byRole(html, "button", "Show")?.attrs["aria-expanded"]).toBe("false");
    expect(html).toContain("text of m1");
    expect(html).toContain("text of m4");
    expect(html).not.toContain("text of m2");
    expect(html).not.toContain("text of m3");
  });

  it("collapses nobody once the contacts say nobody is blocked, whatever a cached page's flag says", () => {
    const html = timeline({ contacts: [] });
    expect(hasPart(html, "blocked-messages", "bar")).toBe(false);
    expect(html).toContain("text of m2");
  });
});

describe("ScopedBlockedRun", () => {
  const [run] = groupScopedMessages(
    [message("m2", BLOCKED, BASE + MINUTE, true), message("m1", BLOCKED, BASE, true)],
    null,
    scopedBlockedAuthors([BLOCKED_CONTACT]),
  );

  function renderRun(highlightedKey: string | null, revealed: readonly string[] = []): string {
    if (run === undefined) throw new Error("no run");
    const store = createRevealedStore();
    store.set(new Set(revealed));
    return render(
      <ScopedBlockedRun
        group={run}
        info={{ index: 0, highlightedKey, holdPosition: () => {} }}
        store={store}
        renderAuthorGroup={(group) => <p>{group.messages.map((entry) => entry.content.kind).join(",")} {group.key}</p>}
      />,
    );
  }

  it("stays collapsed until shown", () => {
    const html = renderRun(null);
    expect(byRole(html, "button", "Show")?.attrs["aria-expanded"]).toBe("false");
    expect(hasPart(html, "blocked-messages", "body")).toBe(false);
  });

  it("shows its author groups under the row once revealed, with Hide controlling them", () => {
    const html = renderRun(null, ["m1"]);
    const hide = byRole(html, "button", "Hide");
    expect(hide?.attrs["aria-expanded"]).toBe("true");
    expect(html).toContain(`id="${hide?.attrs["aria-controls"] ?? ""}"`);
    expect(html).toContain("available m1");
  });

  it("shows itself for a jump to one of its messages", () => {
    const html = renderRun("m2");
    expect(byRole(html, "button", "Hide")).not.toBeNull();
    expect(hasPart(html, "blocked-messages", "body")).toBe(true);
  });
});

describe("a blocked author's search result or pin", () => {
  function row(blocked: { shown: boolean } | null): string {
    return render(
      <ScopedSearchResultRow
        author="Yuki"
        authorId={"y".repeat(64)}
        time={{ label: "12:00", dateTime: "2026-09-25T09:00:00.000Z" }}
        excerpt={{ cut: false, before: "a secret plan", match: "", after: "" }}
        busy={false}
        outcome={null}
        onActivate={() => {}}
        onKeepLoading={() => {}}
        onKeyDown={() => {}}
        blocked={blocked === null ? null : { shown: blocked.shown, onToggle: () => {} }}
      />,
    );
  }

  it("collapses to the blocked row until shown", () => {
    const html = row({ shown: false });
    expect(textContent(parseMarkup(html))).toContain("1 message from someone you blocked");
    expect(byRole(html, "button", "Show")).not.toBeNull();
    expect(html).not.toContain("Yuki");
    expect(html).not.toContain("a secret plan");
  });

  it("shows the result under the row once shown, with Hide", () => {
    const html = row({ shown: true });
    expect(byRole(html, "button", "Hide")?.attrs["aria-expanded"]).toBe("true");
    expect(html).toContain("Yuki");
    expect(html).toContain("a secret plan");
  });

  it("leaves everyone else's results as they are", () => {
    const html = row(null);
    expect(hasPart(html, "blocked-messages", "bar")).toBe(false);
    expect(html).toContain("a secret plan");
  });
});

describe("the voice Blocked notice", () => {
  function participant(overrides: Partial<ScopedVoiceParticipant> = {}): ScopedVoiceParticipant {
    return { video: false,
      accountId: BLOCKED,
      displayName: "Yuki",
      deviceId: "f-device",
      muted: false,
      deafened: false,
      sinceMs: 1,
      isLocal: false,
      link: { state: "connected", path: "direct", initiator: true },
      blocked: false,
      ...overrides,
    };
  }

  it("says Blocked, and that nothing of them plays, for assistive technology too", () => {
    const text = textContent(parseMarkup(render(<ScopedVoiceBlockedTag />)));
    expect(text).toContain("Blocked");
    expect(text).toContain("You blocked them, so you don't hear them.");
  });

  it("stands by a blocked participant's name on the stage, in the list and under the channel", () => {
    const [blockedTile] = voiceTiles([participant({ blocked: true })], true, () => "Yuki", new Map());
    const [plainTile] = voiceTiles([participant()], true, () => "Yuki", new Map());
    if (blockedTile === undefined || plainTile === undefined) throw new Error("no tile");
    expect(blockedTile.blocked).toBe(true);
    for (const html of [
      render(<ScopedVoiceTile tile={blockedTile} speaking={false} />),
      render(<ScopedVoiceListRow tile={blockedTile} speaking={false} />),
      render(
        <ScopedVoiceParticipantRow participant={participant({ blocked: true })} name="Yuki" speaking={false} />,
      ),
    ]) {
      expect(hasPart(html, "voice-blocked", "root")).toBe(true);
    }
    for (const html of [
      render(<ScopedVoiceTile tile={plainTile} speaking={false} />),
      render(<ScopedVoiceParticipantRow participant={participant()} name="Yuki" speaking={false} />),
    ]) {
      expect(hasPart(html, "voice-blocked", "root")).toBe(false);
    }
  });

  it("speaks Turkish", () => {
    expect(textContent(parseMarkup(render(<ScopedVoiceBlockedTag />, "tr")))).toContain("Engellendi");
  });
});
