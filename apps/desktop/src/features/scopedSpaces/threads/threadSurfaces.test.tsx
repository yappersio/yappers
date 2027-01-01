import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedMessage } from "../../../bridge/scopedMessageDto";
import type { ScopedThreadSummary } from "../../../bridge/scopedThreadDto";
import { scopedSendMessage } from "../../../bridge/scopedMessagesBridge";
import type { ScopedChannelSummary } from "../../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole, hasPart, parseMarkup, textContent } from "../../../test/markup";
import { MentionEnvironmentProvider } from "../../messageBody/mentionEnvironment";
import { ScopedComposer } from "../ScopedComposer";
import { ScopedMessageRow } from "../ScopedMessageRow";
import { scopedSendKey, scopedTargetKey, sendScoped } from "../scopedSendQueue";
import { encodeSendIntent, planHydration } from "../../../state/sendIntents";
import { groupScopedMessages, scopedTimeFormat } from "../scopedTimelineAdapter";

import { ScopedForumView } from "./ScopedForumView";
import { ScopedThreadPanel } from "./ScopedThreadPanel";
import { ScopedThreadStartedLine } from "./ScopedThreadSummaryBox";
import { threadScopeId } from "./threadModel";
import { ScopedThreadsList } from "./ScopedThreadsList";
import { SidebarThreadRows, SidebarThreadsContext } from "./ScopedSidebarThreads";
import { ThreadActionsProvider, type ThreadActions } from "./ThreadActionsContext";
import type { ReadState } from "./useScopedThreadData";

// The hooks read the backend; a static render sees only their first state, so each is scripted.
const reads = vi.hoisted(() => ({
  threads: { status: "loading" } as unknown,
  tags: { status: "loading" } as unknown,
}));
vi.mock("./useScopedThreadData", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./useScopedThreadData")>()),
  useChannelThreads: () => ({ state: reads.threads, reload: () => undefined }),
  useForumTags: () => ({ state: reads.tags, reload: () => undefined }),
  useSidebarThreads: () => ({ state: { status: "loading" }, reload: () => undefined }),
}));

vi.mock("../../messageBody/linkPreviewsSettingsStore", async (original) => ({
  ...(await original<typeof import("../../messageBody/linkPreviewsSettingsStore")>()),
  usePreviewsEnabled: () => true,
  usePreviewsAllowed: () => true,
}));

vi.mock("../../../bridge/scopedMessagesBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../bridge/scopedMessagesBridge")>()),
  scopedSendMessage: vi.fn(),
}));

/** The middle dot that separates the parts of a thread's summary line. */
const DOT = ` ${String.fromCharCode(0xb7)} `;
const ACCOUNT = "f".repeat(64);
const SPACE = "a".repeat(64);
const CHANNEL = "b".repeat(64);
const AUTHOR = "d".repeat(64);
const ANCHOR = "9".repeat(64);

function ready<T>(data: T): ReadState<T> {
  return { status: "ready", data };
}

function thread(id: string, overrides: Partial<ScopedThreadSummary> = {}): ScopedThreadSummary {
  return {
    threadId: id.repeat(64).slice(0, 64),
    anchor: id.repeat(64).slice(0, 64),
    channelId: CHANNEL,
    creatorAccountId: AUTHOR,
    createdAtMs: 1_000,
    title: `thread ${id}`,
    archived: false,
    locked: false,
    hidden: false,
    hiddenForMe: false,
    following: false,
    autoArchive: "24h",
    tags: [],
    standalone: false,
    replyCount: 0,
    lastActivityMs: 1_000,
    lastMessage: null,
    unread: 0,
    readAtMs: null,
    canManage: false,
    ...overrides,
  };
}

function message(overrides: Partial<ScopedMessage> = {}): ScopedMessage {
  return {
    messageId: "m".repeat(64),
    createOperationId: ANCHOR,
    authorAccountId: AUTHOR,
    authorDeviceId: "e".repeat(64),
    createdAtMs: 1_700_000_000_000,
    edited: false,
    content: { kind: "available", text: "hello", attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
    ...overrides,
  };
}

const NAMING = {
  localAccountId: ACCOUNT,
  localName: null,
  youLabel: "You",
  contacts: [],
  memberNames: new Map([[AUTHOR, "Sam"]]),
};

const ACTIONS: ThreadActions = {
  canCreate: true,
  openThread: () => undefined,
  createThread: () => undefined,
  openThreadList: () => undefined,
};

function shell(children: ReactNode, actions: ThreadActions | null = ACTIONS) {
  return (
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <MentionEnvironmentProvider names={[]} selfNames={[]}>
          <ThreadActionsProvider value={actions}>{children}</ThreadActionsProvider>
        </MentionEnvironmentProvider>
      </I18nProvider>
    </MemoryRouter>
  );
}

function rowProps(overrides: Partial<ScopedMessage> = {}) {
  return {
    spaceId: SPACE,
    channelId: CHANNEL,
    channelName: "general",
    message: message(overrides),
    localAccountId: ACCOUNT,
    timeFormat: scopedTimeFormat("en"),
    editing: false,
    highlighted: false,
    canDeleteOthers: false,
    canPin: false,
    canReact: false,
    naming: NAMING,
    onEdit: () => undefined,
  };
}

function count(html: string, scope: string, part: string): number {
  return (html.match(new RegExp(`data-scope="${scope}" data-part="${part}"`, "gu")) ?? []).length;
}

beforeEach(() => {
  reads.threads = { status: "loading" };
  reads.tags = { status: "loading" };
  vi.mocked(scopedSendMessage).mockReset();
});

describe("layout contract: nothing new under an ordinary message", () => {
  it("draws no thread element under a message that has none, with or without threads on offer", () => {
    for (const actions of [ACTIONS, null]) {
      const html = renderToStaticMarkup(shell(<ScopedMessageRow {...rowProps()} />, actions));
      expect(html).not.toContain("space-thread");
    }
  });

  it("draws no thread element under a reply either", () => {
    const html = renderToStaticMarkup(
      shell(
        <ScopedMessageRow
          {...rowProps({
            replyTo: {
              targetOperationId: "7".repeat(64),
              state: "deleted",
              authorAccountId: AUTHOR,
              authorDisplayName: null,
              excerpt: null,
              hasAttachments: false,
              mentionsReader: false,
            },
          })}
        />,
      ),
    );
    expect(html).not.toContain("space-thread");
  });

  it("gives an anchor with a thread exactly one summary box, with its title and replies", () => {
    const summary = thread("1", {
      title: "Weekend plans",
      replyCount: 3,
      lastActivityMs: Date.now() - 2 * 60_000,
      lastMessage: { createOperationId: "6".repeat(64), authorAccountId: AUTHOR, createdAtMs: Date.now() - 2 * 60_000, preview: "see you there" },
    });
    const html = renderToStaticMarkup(shell(<ScopedMessageRow {...rowProps({ thread: summary })} />));
    expect(count(html, "space-thread-summary", "root")).toBe(1);
    const box = byRole(html, "button", "Open thread: Weekend plans");
    expect(box).not.toBeNull();
    const words = textContent(box!);
    expect(words).toContain("Weekend plans");
    expect(words).toContain("Sam: see you there");
    expect(words).toContain(`3 replies${DOT}last reply 2m`);
  });

  it("says so when a thread has no replies yet", () => {
    const html = renderToStaticMarkup(shell(<ScopedMessageRow {...rowProps({ thread: thread("1") })} />));
    expect(textContent(byRole(html, "button", "Open thread: thread 1")!)).toContain("No replies yet");
  });

  it("draws the box only where threads are offered", () => {
    const html = renderToStaticMarkup(shell(<ScopedMessageRow {...rowProps({ thread: thread("1") })} />, null));
    expect(html).not.toContain("space-thread-summary");
  });

  it("draws no summary under a message inside a thread, even one that carries a summary", () => {
    const html = renderToStaticMarkup(
      shell(<ScopedMessageRow {...rowProps({ threadId: ANCHOR, thread: thread("1", { standalone: true }) })} />),
    );
    expect(html).not.toContain("space-thread-summary");
  });
});

describe("a standalone thread's first message in the timeline", () => {
  const LINE = message({ threadId: ANCHOR, thread: thread("1", { title: "Release notes", standalone: true }) });
  // The author's ordinary messages just before and after the line, inside five minutes.
  const before = message({ messageId: "1".repeat(64), createOperationId: "1".repeat(64), createdAtMs: LINE.createdAtMs - 60_000 });
  const after = message({ messageId: "2".repeat(64), createOperationId: "2".repeat(64), createdAtMs: LINE.createdAtMs + 60_000 });
  const newestFirst = [after, LINE, before];

  it("is a group of its own, never inside its author's group", () => {
    const groups = groupScopedMessages(newestFirst, null, new Set(), undefined, true);
    expect(groups.map((group) => group.messages.map((one) => one.messageId))).toEqual([
      [before.messageId],
      [LINE.messageId],
      [after.messageId],
    ]);
    expect(groups.map((group) => group.threadLine === true)).toEqual([false, true, false]);
  });

  it("is an ordinary message where the timeline shows no thread lines (inside the thread, or no threads)", () => {
    const groups = groupScopedMessages(newestFirst, null, new Set());
    expect(groups).toHaveLength(1);
    expect(groups[0].threadLine).toBeUndefined();
    expect(groups[0].messages).toHaveLength(3);
  });

  it("is one small system line with the author, the title and a link to all threads", () => {
    const html = renderToStaticMarkup(
      shell(<ScopedThreadStartedLine thread={LINE.thread!} authorAccountId={AUTHOR} naming={NAMING} />),
    );
    expect(count(html, "space-thread-line", "root")).toBe(1);
    const words = textContent(parseMarkup(html));
    expect(words).toContain("Sam");
    expect(words).toContain("started a thread:");
    expect(words).toContain("Release notes");
    expect(words).toContain("See all threads");
    expect(byRole(html, "button", "Open thread: Release notes")).not.toBeNull();
    // A row of its own: no author header, avatar, gutter or message row.
    expect(html).not.toContain("message-group");
    expect(hasPart(html, "message-row", "row")).toBe(false);
    expect(hasPart(html, "message-row", "gutter")).toBe(false);
    expect(html).not.toContain('data-scope="avatar"');
    expect(html).not.toContain("hello");
  });
});

describe("the thread line's stylesheets", () => {
  const nodeFs: string = "node:fs";
  const read = async (path: string) =>
    ((await import(/* @vite-ignore */ nodeFs)) as { readFileSync(path: URL, encoding: "utf8"): string })
      .readFileSync(new URL(path, import.meta.url), "utf8");

  // The declarations of the rule that opens with `selector`.
  const blockOf = (css: string, selector: string) => {
    const start = css.indexOf(selector);
    return start < 0 ? "" : css.slice(start + selector.length, css.indexOf("}", start));
  };

  it("starts the line on the message text column, with the message values of each of the seven looks", async () => {
    const feature = await read("../../../styles/features/threads.css");
    const root = blockOf(feature, ".hub-scope-space-thread-line.hub-part-root {");
    const inline = /padding-inline:([^;]*);/u.exec(root)?.[1] ?? "";
    for (const value of ["--hub-message-pad-inline", "--hub-message-avatar", "--hub-message-gap"]) {
      expect(inline).toContain(value);
    }
    const skins = await read("../../../styles/skins/threads.css");
    for (const look of ["sky", "night", "lens", "horizon", "pixel", "relay", "terminal"]) {
      const block = blockOf(skins, `.hub-exp-${look} .hub-scope-space-thread-line.hub-part-root {`);
      for (const value of ["--hub-message-pad-inline:", "--hub-message-avatar:", "--hub-message-gap:"]) {
        expect(block, look).toContain(value);
      }
    }
    const manifest = await read("../../../styles/imports/p3.css");
    expect(manifest).toContain('@import url("../skins/threads.css") layer(hub.skins);');
  });
});

describe("the sidebar's thread rows", () => {
  const rows = (map: Map<string, { channelId: string; threads: ScopedThreadSummary[]; more: number }> | null, channel = CHANNEL) =>
    renderToStaticMarkup(
      shell(
        <SidebarThreadsContext.Provider value={map}>
          <ul>
            <SidebarThreadRows channelId={channel} />
          </ul>
        </SidebarThreadsContext.Provider>,
      ),
    );

  it("adds nothing for a channel without threads, so its row and its neighbours keep their heights", () => {
    expect(rows(null)).toBe("<ul></ul>");
    expect(rows(new Map())).toBe("<ul></ul>");
    expect(rows(new Map([[CHANNEL, { channelId: CHANNEL, threads: [], more: 0 }]]))).toBe("<ul></ul>");
    expect(rows(new Map([["z".repeat(64), { channelId: "z".repeat(64), threads: [thread("1")], more: 2 }]]))).toBe("<ul></ul>");
  });

  it("adds nothing where the scene offers no threads", () => {
    const html = renderToStaticMarkup(
      shell(
        <SidebarThreadsContext.Provider value={new Map([[CHANNEL, { channelId: CHANNEL, threads: [thread("1")], more: 0 }]])}>
          <ul>
            <SidebarThreadRows channelId={CHANNEL} />
          </ul>
        </SidebarThreadsContext.Provider>,
        null,
      ),
    );
    expect(html).toBe("<ul></ul>");
  });

  it("lists the thread titles with their unread counts, then 'N more threads'", () => {
    const html = rows(
      new Map([
        [
          CHANNEL,
          { channelId: CHANNEL, threads: [thread("1", { title: "Plans", unread: 3 }), thread("2", { title: "Bugs" })], more: 4 },
        ],
      ]),
    );
    expect(count(html, "channel-thread-row", "root")).toBe(2);
    expect(byRole(html, "button", "Thread: Plans")).not.toBeNull();
    expect(byRole(html, "button", "Thread: Bugs")).not.toBeNull();
    expect(count(html, "unread-count", "root")).toBe(1);
    expect(byRole(html, "button", "4 more threads")).not.toBeNull();
  });

  it("says '1 more thread' for one", () => {
    const html = rows(new Map([[CHANNEL, { channelId: CHANNEL, threads: [], more: 1 }]]));
    expect(byRole(html, "button", "1 more thread")).not.toBeNull();
  });
});

describe("the Threads list", () => {
  const list = (initialTab: "active" | "archived" = "active", canCreate = true) =>
    renderToStaticMarkup(
      shell(
        <ScopedThreadsList
          spaceId={SPACE}
          channelId={CHANNEL}
          channelName="general"
          naming={NAMING}
          canCreate={canCreate}
          initialTab={initialTab}
          onNewThread={() => undefined}
          onOpen={() => undefined}
        />,
      ),
    );

  it("leaves Close to the shell's panel header: no close of its own", () => {
    reads.threads = ready([thread("1")]);
    const html = list();
    expect(byRole(html, "button", "Close threads")).toBeNull();
    expect(html).not.toMatch(/aria-label="Close/u);
    expect(byRole(html, "button", "New thread")).not.toBeNull();
  });

  it("splits Active from Archived", () => {
    reads.threads = ready([
      thread("1", { title: "live one" }),
      thread("2", { title: "old one", archived: true }),
    ]);
    const active = list("active");
    expect(byRole(active, "button", "Open thread: live one")).not.toBeNull();
    expect(byRole(active, "button", "Open thread: old one")).toBeNull();
    const archived = list("archived");
    expect(byRole(archived, "button", "Open thread: old one")).not.toBeNull();
    expect(byRole(archived, "button", "Open thread: live one")).toBeNull();
  });

  it("drops a thread the reader hid for itself", () => {
    reads.threads = ready([thread("1", { title: "mine", hiddenForMe: true }), thread("2", { title: "kept" })]);
    const html = list();
    expect(byRole(html, "button", "Open thread: mine")).toBeNull();
    expect(byRole(html, "button", "Open thread: kept")).not.toBeNull();
  });

  it("shows a moderator-hidden thread dimmed, with Unhide, for a manager", () => {
    reads.threads = ready([thread("1", { title: "removed", hidden: true, canManage: true })]);
    const html = list();
    expect(html).toContain("data-hidden");
    expect(textContent(byRole(html, "button", "Open thread: removed")!)).toBeDefined();
    expect(byRole(html, "button", "Unhide")).not.toBeNull();
    expect(html).toContain("Hidden");
  });

  it("offers New thread only to a holder of `create_threads`", () => {
    reads.threads = ready([]);
    expect(byRole(list("active", true), "button", "New thread")).not.toBeNull();
    expect(byRole(list("active", false), "button", "New thread")).toBeNull();
  });

  it("says what an empty tab means", () => {
    reads.threads = ready([thread("1", { archived: true })]);
    expect(list("active")).toContain("No active threads");
    expect(list("archived")).not.toContain("Nothing archived yet");
  });

  it("shows a thread's unread count, lock and last reply", () => {
    reads.threads = ready([
      thread("1", {
        title: "busy",
        unread: 5,
        locked: true,
        replyCount: 2,
        lastMessage: { createOperationId: "6".repeat(64), authorAccountId: AUTHOR, createdAtMs: Date.now() - 3 * 3_600_000, preview: "ok" },
      }),
    ]);
    const html = list();
    expect(count(html, "unread-count", "root")).toBe(1);
    expect(html).toContain("Locked");
    expect(textContent(byRole(html, "button", "Open thread: busy")!)).toContain(`2 replies${DOT}last reply 3h`);
  });
});

describe("the forum's post list", () => {
  const forum = (canCreate = true) =>
    renderToStaticMarkup(
      shell(
        <ScopedForumView
          spaceId={SPACE}
          channel={{ channelId: CHANNEL, name: "ideas", channelType: "forum" } as ScopedChannelSummary}
          naming={NAMING}
          canCreate={canCreate}
        />,
      ),
    );

  it("lists the posts by latest activity with their tags, author and replies", () => {
    reads.tags = ready({ tags: [{ id: 1, name: "Bug", emoji: "B" }, { id: 2, name: "Idea", emoji: null }], requireTag: false });
    reads.threads = ready([
      thread("1", { title: "older", lastActivityMs: 100, tags: [2] }),
      thread("2", { title: "newer", lastActivityMs: 900, tags: [1], replyCount: 4 }),
    ]);
    const html = forum();
    const titles = [...html.matchAll(/aria-label="Open post: ([^"]+)"/gu)].map((match) => match[1]);
    expect(titles).toEqual(["newer", "older"]);
    expect(html).toContain("by Sam");
    expect(html).toContain("4 replies");
    // The filter row: All and each tag.
    expect(byRole(html, "button", "All")).not.toBeNull();
    expect(count(html, "space-forum-tag", "chip")).toBe(3);
    // The tags on the posts.
    expect(count(html, "space-forum-tag", "badge")).toBe(2);
  });

  it("offers New post only to a holder of `create_threads`", () => {
    reads.tags = ready({ tags: [], requireTag: false });
    reads.threads = ready([thread("1")]);
    expect(byRole(forum(true), "button", "New post")).not.toBeNull();
    expect(byRole(forum(false), "button", "New post")).toBeNull();
  });

  it("draws no filter row for a forum without tags", () => {
    reads.tags = ready({ tags: [], requireTag: false });
    reads.threads = ready([thread("1")]);
    expect(forum()).not.toContain('aria-label="Filter by tag"');
  });

  it("invites the first post into an empty forum", () => {
    reads.tags = ready({ tags: [], requireTag: false });
    reads.threads = ready([]);
    expect(forum()).toContain("No posts yet");
  });
});

describe("the thread panel", () => {
  const panel = (full = false, opener: { initial?: ScopedThreadSummary; created?: boolean } = {}) =>
    renderToStaticMarkup(
      shell(
        <ScopedThreadPanel
          accountId={ACCOUNT}
          spaceId={SPACE}
          channel={{ channelId: CHANNEL, name: "general", channelType: "text" } as ScopedChannelSummary}
          channels={[]}
          anchor={ANCHOR}
          {...opener}
          localName={null}
          contacts={[]}
          ownerAccountId={null}
          members={null}
          roles={null}
          canDeleteOthers={false}
          canReact
          canAttachFiles
          canSendInThreads
          canManageExpressions={false}
          canManageChannels={false}
          full={full}
          onToggleFull={() => undefined}
          onClose={() => undefined}
          onOpenChannel={() => undefined}
          composerRef={{ current: null }}
        />,
      ),
    );

  it("says a thread is gone once the list was read without it", () => {
    reads.threads = ready([thread("1")]);
    const html = panel();
    expect(html).toContain("This thread isn&#x27;t available anymore.");
    expect(byRole(html, "button", "Open full size")).not.toBeNull();
  });

  it("says so, without messages or a composer, whatever the opener knew of the thread", () => {
    const initial = thread("9", { title: "Hidden since", following: true });
    reads.threads = { status: "loading" };
    const before = panel(false, { initial });
    expect(before).toContain("Hidden since");
    expect(hasPart(before, "space-composer", "root")).toBe(true);
    reads.threads = ready([thread("1")]);
    const html = panel(false, { initial });
    expect(html).toContain("This thread isn&#x27;t available anymore.");
    expect(html).not.toContain("Hidden since");
    expect(hasPart(html, "space-composer", "root")).toBe(false);
    expect(hasPart(html, "space-channel", "messages")).toBe(false);
  });

  it("keeps what the opener knew while the list cannot be read", () => {
    reads.threads = { status: "error", errorCode: "backend_unavailable", data: null };
    expect(panel(false, { initial: thread("9", { title: "Plans" }) })).toContain("Plans");
  });

  it("does not call a thread gone that was started just now and is not listed yet", () => {
    reads.threads = ready([thread("1")]);
    expect(panel(false, { created: true })).not.toContain("available anymore");
    reads.threads = ready([thread("1"), thread("9", { title: "Fresh" })]);
    expect(panel(false, { created: true })).toContain("Fresh");
  });

  it("has no close of its own in the context column, where the shell's panel header has the one Close", () => {
    reads.threads = ready([thread("1"), thread(ANCHOR.slice(0, 1))]);
    expect(byRole(panel(), "button", "Close thread")).toBeNull();
    expect(panel()).not.toMatch(/aria-label="Close/u);
  });

  it("keeps its Close at full size, where no panel header frames it", () => {
    reads.threads = ready([]);
    expect(byRole(panel(true), "button", "Close thread")).not.toBeNull();
  });

  it("shows nothing about a thread it is still waiting to read", () => {
    reads.threads = { status: "loading" };
    expect(panel()).not.toContain("isn&#x27;t available");
  });

  it("offers the way back from the full-size view", () => {
    reads.threads = ready([]);
    const html = panel(true);
    expect(byRole(html, "button", "Back to channel")).not.toBeNull();
    expect(byRole(html, "button", "Open full size")).toBeNull();
  });
});

describe("the composer in thread mode", () => {
  const composer = (thread?: string) =>
    renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedComposer
          accountId={ACCOUNT}
          spaceId={SPACE}
          channelId={CHANNEL}
          channelName="news"
          thread={thread}
          readOnly={false}
          canAttach
          canPoll={false}
          members={null}
          contacts={[]}
          localName={null}
          editing={null}
          onEditLast={() => undefined}
          onEditEnd={() => undefined}
        />
      </I18nProvider>,
    );
  const parts = (html: string) => [...html.matchAll(/data-scope="([^"]+)" data-part="([^"]+)"/gu)].map((match) => `${match[1]}/${match[2]}`);

  it("keeps the channel composer's structure: the same parts in the same order, its own typing line included", () => {
    expect(parts(composer(ANCHOR))).toEqual(parts(composer()));
    expect(parts(composer(ANCHOR))).toContain("typing-line/root");
  });

  it("queues a thread's message under the thread, apart from the channel's rows", async () => {
    vi.mocked(scopedSendMessage).mockResolvedValue({ messageId: "a".repeat(64), operationId: "b".repeat(64) });
    const target = { spaceId: SPACE, channelId: CHANNEL, thread: ANCHOR, mentions: [AUTHOR] };
    expect(scopedTargetKey(target)).toBe(scopedSendKey(SPACE, threadScopeId(CHANNEL, ANCHOR)));
    expect(scopedTargetKey(target)).not.toBe(scopedSendKey(SPACE, CHANNEL));
    await sendScoped(target, "hi", "r".repeat(32));
    expect(scopedSendMessage).toHaveBeenCalledWith(SPACE, CHANNEL, "hi", null, [AUTHOR], [], "r".repeat(32), ANCHOR);
  });

  it("sends a channel's message without a thread, under the channel's own key", async () => {
    vi.mocked(scopedSendMessage).mockResolvedValue({ messageId: "a".repeat(64), operationId: "b".repeat(64) });
    const target = { spaceId: SPACE, channelId: CHANNEL };
    expect(scopedTargetKey(target)).toBe(scopedSendKey(SPACE, CHANNEL));
    await sendScoped(target, "hi");
    expect(scopedSendMessage).toHaveBeenCalledWith(SPACE, CHANNEL, "hi", null, [], [], null);
  });

  it("keeps the thread through a restart: the kept intent names it", () => {
    const encoded = encodeSendIntent({ kind: "space", spaceId: SPACE, channelId: CHANNEL, thread: ANCHOR, text: "hi" });
    expect(JSON.parse(encoded)).toMatchObject({ thread: ANCHOR });
    const plan = planHydration([{ requestId: "r".repeat(32), intent: encoded, state: "queued", errorCode: null, createdAtMs: 1 }], () => ({}), (intent) => intent);
    expect(plan.space[0]?.target).toMatchObject({ thread: ANCHOR, spaceId: SPACE });
  });
});
