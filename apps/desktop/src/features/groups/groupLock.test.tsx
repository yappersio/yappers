// A group's own page across its lock: what shows, what stays closed after the gate passes, and when
// its messages are asked for. The page is the real one; what it draws is scripted.

import { act } from "react";
import type { Root } from "react-dom/client";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { ChatLockStatus } from "../../bridge/chatLockBridge";
import type { GroupInfo } from "../../bridge/groupsBridge";
import { scopedChannelMessages } from "../../bridge/scopedMessagesBridge";
import { ContextColumnContext, type ContextColumnControl } from "../../app/shell/RegionSlots";
import { I18nProvider } from "../../i18n/I18nProvider";
import { installMiniDom } from "../../test/miniDom";
import { chatLockStore } from "../chatLock/chatLockStore";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { scopedChannelMessagesKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { GroupChatPage } from "./GroupChatPage";

const world = vi.hoisted(() => ({ mobile: false, header: null as (() => void) | null }));
const ACCOUNT = "a".repeat(64), GROUP = "9".repeat(64), CHANNEL = "7".repeat(64);
const INFO = { groupId: GROUP, textChannelId: CHANNEL, name: "Plans", memberCount: 2, previewMembers: [] } as unknown as GroupInfo;
const KEY = scopedChannelMessagesKey(GROUP, CHANNEL);

vi.mock("../../shared/platform/mobileRuntime", async (original) => ({
  ...(await original<typeof import("../../shared/platform/mobileRuntime")>()), isMobileRuntime: () => world.mobile,
}));
vi.mock("./groupData", () => ({ useGroups: () => ({ groups: [INFO], calls: {} }), refreshGroups: vi.fn() }));
vi.mock("./GroupInfoSheet", () => ({ GroupInfoSheet: () => <i>info sheet</i> }));
vi.mock("./GroupCallStage", () => ({ GroupCallStage: () => null }));
vi.mock("./GroupPhoto", () => ({ GroupPhoto: () => null }));
vi.mock("../messages/MessagesNav", () => ({ MessagesNav: () => null }));
vi.mock("../calls/cameraHooks", () => ({ useCameraJoin: () => false }));
vi.mock("../calls/CameraViews", () => ({ CameraIconButton: () => null }));
vi.mock("../chatLock/LockedChatGate", () => ({ LockedChatGate: () => <i>gate</i> }));
vi.mock("../../mobile/MobileChatHeader", () => ({
  MobileChatHeader: (props: { onOpen(): void }) => { world.header = props.onOpen; return null; },
}));
vi.mock("../../shared/ui/primitive/HubButton", () => ({ HubButton: () => null, HubIconButton: () => null }));
vi.mock("../../bridge/scopedSpacesBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/scopedSpacesBridge")>()), scopedSetOnScreen: vi.fn(async () => undefined),
}));
vi.mock("../../bridge/scopedMessagesBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/scopedMessagesBridge")>()), scopedChannelMessages: vi.fn(),
}));
vi.mock("../scopedSpaces/scopedSpaceQueries", async (original) => ({
  ...(await original<typeof import("../scopedSpaces/scopedSpaceQueries")>()),
  fetchScopedSpaceChannels: vi.fn(async () => undefined), fetchScopedSpaceMembers: vi.fn(async () => undefined),
}));
vi.mock("../scopedSpaces/ScopedChannelView", () => ({
  ScopedChannelView: ({ entry }: { entry: { messages?: { content: { text?: string } }[] } | null }) =>
    <i>chat: {entry?.messages?.map((row) => row.content.text ?? "placeholder").join()}</i>,
}));

const status = (seq: number, sessionOpen: boolean): ChatLockStatus => ({
  canLock: true, deviceAuth: false, appPassword: true, entryVisible: true, entryUnread: 0, codeSet: false,
  locked: [`group:${GROUP}`], sessionOpen, seq,
});
const row = (content: unknown) => ({ messageId: "1".repeat(64), createOperationId: "1".repeat(64), createdAtMs: 1, content, reactions: [], replyTo: null });

let root: Root;
let container: ReturnType<ReturnType<typeof installMiniDom>["createElement"]>;
const column = { shown: false, hide: vi.fn(() => { column.shown = false; }), reveal: vi.fn(() => { column.shown = true; }) };

async function draw() {
  const control: ContextColumnControl = { mode: "overlay", suspended: false, ...column };
  await act(async () => root.render(
    <MemoryRouter initialEntries={[`/messages/groups/${GROUP}`]}>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ContextColumnContext.Provider value={control}>
          <Routes><Route path="/messages/groups/:groupId"
            element={<GroupChatPage accountId={ACCOUNT} contacts={[]} localName={null} />} /></Routes>
        </ContextColumnContext.Provider>
      </I18nProvider>
    </MemoryRouter>,
  ));
}
const lock = (seq: number) => act(async () => chatLockStore.getState().applyStatus(status(seq, false)));
const unlock = (seq: number) => act(async () =>
  chatLockStore.getState().applySession({ status: status(seq, true), chats: [`group:${GROUP}`], entryHidden: false }));

beforeEach(async () => {
  const document = installMiniDom();
  const { createRoot } = await import("react-dom/client");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container as unknown as Element);
  world.mobile = false;
  column.shown = false;
  column.hide.mockClear();
  // The host answers with placeholders while the session is closed.
  vi.mocked(scopedChannelMessages).mockReset().mockImplementation(async () => {
    const open = chatLockStore.getState().status?.sessionOpen === true;
    return { messages: [row(open ? { kind: "available", text: "hello", attachments: [] } : { kind: "locked" })], nextCursor: null, locked: !open } as never;
  });
  scopedSpaceQueryStore.getState().activateAccount(ACCOUNT);
  scopedSpaceQueryStore.getState().replace(`channels:${GROUP}`, { kind: "channels", spaceId: GROUP, status: "ready",
    channels: [{ channelId: CHANNEL, channelType: "text", name: "chat" }] as never, categories: [], requestGeneration: 1, errorCode: null });
  chatLockStore.setState({ status: null, session: null, lockedView: false });
});
afterEach(async () => {
  await act(async () => root.unmount());
  scopedSpaceQueryStore.getState().reset();
  chatLockStore.setState({ status: null, session: null, lockedView: false });
  vi.unstubAllGlobals();
});

it("asks for nothing behind the gate and shows the messages the moment it passes", async () => {
  await lock(1);
  await draw();
  expect(container.textContent).toBe("gate");
  expect(scopedChannelMessages).not.toHaveBeenCalled();
  await unlock(2);
  expect(scopedChannelMessages).toHaveBeenCalledTimes(1);
  expect(container.textContent).toContain("chat: hello");
});

it("holds no placeholder rows when the first status comes after the page was read", async () => {
  await draw();
  expect(scopedSpaceQueryStore.getState().entries[KEY]).toBeUndefined();
  await lock(1);
  await unlock(2);
  expect(container.textContent).toContain("chat: hello");
});

it("closes the info sheet with the chat, and leaves it closed after the gate passes", async () => {
  await unlock(1);
  await draw();
  const identity = container.querySelectorAll("button")[0]!;
  await act(async () => identity.click());
  expect(container.textContent).toContain("info sheet");
  await lock(2);
  expect(container.textContent).toBe("gate");
  await unlock(3);
  expect(container.textContent).toContain("chat: hello");
  expect(container.textContent).not.toContain("info sheet");
});

it("closes a phone's drawer with the chat", async () => {
  world.mobile = true;
  await unlock(1);
  await draw();
  await act(async () => world.header!());
  await draw();
  expect(container.textContent).toContain("info sheet");
  await lock(2);
  expect(column.hide).toHaveBeenCalledTimes(1);
  await draw();
  await unlock(3);
  await draw();
  expect(container.textContent).not.toContain("info sheet");
  expect(column.shown).toBe(false);
});
