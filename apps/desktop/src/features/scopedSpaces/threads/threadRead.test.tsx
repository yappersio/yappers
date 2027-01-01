// When a thread counts as read: only while its newest end is on screen in an attended window, as a
// channel's view decides it. The real conversation runs over a scripted timeline and message read.

import { act } from "react";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { ScopedMessage } from "../../../bridge/scopedMessageDto";
import type { ScopedChannelSummary } from "../../../bridge/scopedSpacesBridge";
import { scopedMarkThreadRead } from "../../../bridge/scopedThreadsBridge";
import type { ScopedThreadSummary } from "../../../bridge/scopedThreadDto";
import { I18nProvider } from "../../../i18n/I18nProvider";
import { installMiniDom } from "../../../test/miniDom";
import type { ScopedChannelTimelineProps } from "../ScopedChannelTimeline";
import { ScopedThreadChat } from "./ScopedThreadChat";
import type { ThreadAbilities } from "./threadModel";
import type { ThreadMessagesView } from "./useScopedThreadData";

const world = vi.hoisted(() => ({
  attended: true,
  returns: new Set<() => void>(),
  timeline: null as ScopedChannelTimelineProps | null,
  view: null as unknown,
}));
vi.mock("../../../app/notifications/windowAttention", () => ({
  windowAttention: {
    attended: () => world.attended,
    onAttended(listener: () => void) { world.returns.add(listener); return () => world.returns.delete(listener); },
  },
}));
vi.mock("../../../app/notifications/inboxStore", () => ({ recordInboxThreadRead: vi.fn() }));
vi.mock("../../../bridge/scopedThreadsBridge", async (original) => ({
  ...(await original<typeof import("../../../bridge/scopedThreadsBridge")>()), scopedMarkThreadRead: vi.fn(async () => undefined),
}));
vi.mock("../ScopedChannelView", () => ({ useDelayed: () => false }));
vi.mock("../ScopedChannelTimeline", () => ({
  ScopedChannelTimeline: (props: ScopedChannelTimelineProps) => { world.timeline = props; return null; },
}));
vi.mock("../ScopedComposer", () => ({ ScopedComposer: () => null }));
vi.mock("./useScopedThreadData", () => ({ useThreadMessages: () => world.view }));

const SPACE = "a".repeat(64), CHANNEL = "b".repeat(64), ANCHOR = "9".repeat(64), ACCOUNT = "f".repeat(64);
const reply = (at: number): ScopedMessage => ({
  messageId: String(at).repeat(64), createOperationId: String(at).repeat(64), authorAccountId: "d".repeat(64),
  authorDeviceId: "e".repeat(64), createdAtMs: at, edited: false, content: { kind: "available", text: "hi", attachments: [] },
  delivery: null, reactions: [], pinned: false, blockedAuthor: false, replyTo: null,
});
const noteReader = vi.fn();
const view = (messages: ScopedMessage[], more: Partial<ThreadMessagesView> = {}): ThreadMessagesView => ({
  status: "ready", errorCode: null, messages, hasOlder: false, olderStatus: "idle", loadOlder: async () => false,
  hasNewer: false, newerStatus: "idle", loadNewer: async () => false, showNewest: async () => true,
  noteReader, keepRows: () => undefined, reload: () => undefined, ...more,
});

let root: Root;
async function show(messages: ScopedMessage[], more?: Partial<ThreadMessagesView>) {
  world.view = view(messages, more);
  await act(async () => root.render(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedThreadChat accountId={ACCOUNT} spaceId={SPACE} channel={{ channelId: CHANNEL } as ScopedChannelSummary}
        channels={[]} thread={{ anchor: ANCHOR, title: "Plans", standalone: true } as ScopedThreadSummary}
        abilities={{ send: true } as unknown as ThreadAbilities} localName={null} contacts={[]} ownerAccountId={null}
        members={null} roles={null} canDeleteOthers={false} canReact canAttachFiles canManageExpressions={false}
        canManageChannels={false} onOpenChannel={() => undefined} onUnarchive={null} composerRef={{ current: null }} />
    </I18nProvider>,
  ));
}
const reader = (row: string | null) => act(async () => world.timeline!.onReaderRow!(row));
const comesBack = () => act(async () => { for (const back of [...world.returns]) back(); });

beforeEach(async () => {
  const document = installMiniDom();
  const { createRoot } = await import("react-dom/client");
  const container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container as unknown as Element);
  world.attended = true;
  vi.mocked(scopedMarkThreadRead).mockClear();
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

it("reads a reply that arrives at the newest end, and none below a reader who scrolled up", async () => {
  await show([reply(1)]);
  await reader(null);
  expect(scopedMarkThreadRead).toHaveBeenCalledTimes(1);
  await show([reply(2), reply(1)]);
  expect(scopedMarkThreadRead).toHaveBeenCalledTimes(2);

  await reader(reply(1).messageId);
  await show([reply(3), reply(2), reply(1)]);
  await comesBack();
  expect(scopedMarkThreadRead).toHaveBeenCalledTimes(2);
  await reader(null);
  expect(scopedMarkThreadRead).toHaveBeenCalledTimes(3);
});

it("reads what arrived at the newest end while the window was away once the reader is back", async () => {
  await show([reply(1)]);
  await reader(null);
  world.attended = false;
  await show([reply(2), reply(1)]);
  expect(scopedMarkThreadRead).toHaveBeenCalledTimes(1);
  world.attended = true;
  await comesBack();
  expect(scopedMarkThreadRead).toHaveBeenCalledTimes(2);
});

it("reads nothing while the loaded messages stop short of the newest one", async () => {
  await show([reply(2), reply(1)], { hasNewer: true });
  await reader(null);
  expect(scopedMarkThreadRead).not.toHaveBeenCalled();
  expect(world.timeline!.hasNewer).toBe(true);
});
