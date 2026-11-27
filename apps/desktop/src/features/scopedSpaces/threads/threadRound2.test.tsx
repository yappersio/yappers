import { invoke } from "@tauri-apps/api/core";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { spaceUnread } from "../../../app/shell/switcherModel";
import { parseScopedTypingChanged, scopedChannelTypers, scopedSetTyping } from "../../../bridge/scopedPresenceBridge";
import type { ScopedChannelSummary } from "../../../bridge/scopedSpacesBridge";
import type { ScopedSidebarThreads, ScopedThreadSummary } from "../../../bridge/scopedThreadDto";
import { I18nProvider } from "../../../i18n/I18nProvider";
import { ScopedChannelHeader } from "../ScopedChannelHeader";
import { landingChannel } from "../spaceLanding";
import { currentScopedTypers, watchScopedTyping } from "../scopedTypingWatch";

import { SidebarThreadsContext } from "./ScopedSidebarThreads";
import { ThreadActionsProvider } from "./ThreadActionsContext";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));

const SPACE = "1".repeat(64);
const CHANNEL = "2".repeat(64);
const ANCHOR = "3".repeat(64);
const ALICE = "4".repeat(64);

function channel(overrides: Partial<ScopedChannelSummary> = {}): ScopedChannelSummary {
  return {
    channelId: CHANNEL,
    name: "ideas",
    mode: "read_write",
    channelType: "text",
    isPrivate: false,
    unreadCount: 0,
    categoryId: null,
    topic: null,
    icon: null,
    pinnedCount: 0,
    removedMemberMayRead: false,
    ...overrides,
  };
}

function thread(overrides: Partial<ScopedThreadSummary> = {}): ScopedThreadSummary {
  return {
    threadId: "5".repeat(64), anchor: ANCHOR, channelId: CHANNEL, creatorAccountId: ALICE, createdAtMs: 1,
    title: "Plans", archived: false, locked: false, hidden: false, hiddenForMe: false, following: true,
    autoArchive: "24h", tags: [], standalone: false, replyCount: 0, lastActivityMs: 1, lastMessage: null,
    unread: 0, readAtMs: null, canManage: false, ...overrides,
  };
}

beforeEach(() => vi.mocked(invoke).mockReset());

describe("forum channels count as channels", () => {
  it("lands a Space with only a forum on that forum, never on 'pick a channel'", () => {
    expect(landingChannel("space", [channel({ channelType: "forum" })])).toBe(CHANNEL);
  });

  it("still prefers the first text or forum channel in list order", () => {
    const voice = channel({ channelId: "v".repeat(64), channelType: "voice" });
    const forum = channel({ channelId: "f".repeat(64), channelType: "forum" });
    expect(landingChannel("space", [voice, forum, channel()])).toBe(forum.channelId);
  });

  it("adds a forum's unread count to the Space's", () => {
    const forum = channel({ channelType: "forum", unreadCount: 3 });
    const text = channel({ channelId: "t".repeat(64), unreadCount: 2 });
    const voice = channel({ channelId: "v".repeat(64), channelType: "voice", unreadCount: 9 });
    expect(spaceUnread([forum, text, voice])).toBe(5);
  });
});

describe("typing inside a thread", () => {
  it("names the thread in the command, the read and the event", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await scopedSetTyping(SPACE, CHANNEL, true, ANCHOR);
    expect(invoke).toHaveBeenLastCalledWith("scoped_set_typing", { spaceId: SPACE, channelId: CHANNEL, typing: true, thread: ANCHOR });
    await scopedSetTyping(SPACE, CHANNEL, false);
    expect(vi.mocked(invoke).mock.calls.at(-1)?.[1]).not.toHaveProperty("thread");

    vi.mocked(invoke).mockResolvedValueOnce({ spaceId: SPACE, channelId: CHANNEL, thread: ANCHOR, accountIds: [ALICE] });
    await expect(scopedChannelTypers(SPACE, CHANNEL, ANCHOR)).resolves.toEqual({ spaceId: SPACE, channelId: CHANNEL, thread: ANCHOR, accountIds: [ALICE] });
    expect(parseScopedTypingChanged({ spaceId: SPACE, channelId: CHANNEL, thread: ANCHOR, accountIds: [] }).thread).toBe(ANCHOR);
    expect("thread" in parseScopedTypingChanged({ spaceId: SPACE, channelId: CHANNEL, accountIds: [] })).toBe(false);
  });

  it("refuses an answer for another thread than the one asked", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ spaceId: SPACE, channelId: CHANNEL, accountIds: [] });
    await expect(scopedChannelTypers(SPACE, CHANNEL, ANCHOR)).rejects.toThrow();
  });

  it("keeps a thread's typers apart from the channel's", async () => {
    vi.mocked(invoke).mockImplementation(async (_command, args) => {
      const asked = (args ?? {}) as { thread?: string };
      return { spaceId: SPACE, channelId: CHANNEL, ...(asked.thread === undefined ? {} : { thread: asked.thread }), accountIds: asked.thread === undefined ? [] : [ALICE] };
    });
    const stopThread = watchScopedTyping(SPACE, CHANNEL, ANCHOR);
    const stopChannel = watchScopedTyping(SPACE, CHANNEL);
    await vi.waitFor(() => expect(currentScopedTypers(SPACE, CHANNEL, ANCHOR)).toEqual([ALICE]));
    expect(currentScopedTypers(SPACE, CHANNEL)).not.toEqual([ALICE]);
    stopThread();
    stopChannel();
  });
});

describe("the header's Threads button", () => {
  const header = (rows: Map<string, ScopedSidebarThreads> | null) =>
    renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ThreadActionsProvider value={null}>
          <SidebarThreadsContext.Provider value={rows}>
            <ScopedChannelHeader
              spaceId={SPACE}
              channel={channel()}
              categoryName={null}
              membersOpen={false}
              onToggleMembers={() => undefined}
              pinsOpen={false}
              onTogglePins={() => undefined}
              onToggleThreads={() => undefined}
              sharedOpen={false}
              onToggleShared={() => undefined}
              searchOpen={false}
              onSearchOpenChange={() => undefined}
              onSearchSubmitted={() => undefined}
              onEnterResults={() => undefined}
              searchRef={null}
            />
          </SidebarThreadsContext.Provider>
        </ThreadActionsProvider>
      </I18nProvider>,
    );
  const rows = (...threads: ScopedThreadSummary[]) => new Map([[CHANNEL, { channelId: CHANNEL, threads, more: 0 }]]);

  it("shows the dot only for unread messages in a followed thread of this channel", () => {
    expect(header(rows(thread({ unread: 2 })))).toContain('data-tool="threads" data-unread=""');
    expect(header(rows(thread({ unread: 0 })))).not.toContain("data-unread");
    expect(header(rows(thread({ unread: 2, following: false })))).not.toContain("data-unread");
    expect(header(null)).not.toContain("data-unread");
  });

  it("says what the dot means in words, and keeps the button itself unchanged", () => {
    const html = header(rows(thread({ unread: 2 })));
    expect(html).toContain("Unread messages in threads you follow");
    expect(header(rows())).toContain('aria-label="Threads"');
  });
});
