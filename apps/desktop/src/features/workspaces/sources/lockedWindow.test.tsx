// A Workspace window of a locked chat: nothing of the chat mounts, and so nothing of it loads, until
// the gate passes; then it mounts anew. What a window draws of an open chat is scripted.

import { act, useEffect } from "react";
import type { Root } from "react-dom/client";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { ContactSnapshot } from "../../../bridge/backend";
import type { ChatLockStatus } from "../../../bridge/chatLockBridge";
import { I18nProvider } from "../../../i18n/I18nProvider";
import { installMiniDom } from "../../../test/miniDom";
import { chatLockStore } from "../../chatLock/chatLockStore";
import type { ChatKey } from "../../groups/chatModel";
import type { RoomSource } from "../model/types";
import { RoomContent } from "./WorkspaceSourceContent";

const mounts = vi.hoisted(() => ({ list: [] as string[] }));
function Shown({ name }: { name: string }) {
  useEffect(() => { mounts.list.push(name); }, [name]);
  return <i>{name}</i>;
}
vi.mock("../../chatLock/LockedChatGate", () => ({ LockedChatGate: ({ name }: { name: string }) => <i>gate of {name}</i> }));
vi.mock("../../messages/ConversationPanel", () => ({ ConversationPanel: () => <Shown name="direct chat" /> }));
vi.mock("../../scopedSpaces/ScopedChannelView", () => ({ ScopedChannelView: () => <Shown name="group chat" /> }));
vi.mock("../../scopedSpaces/ScopedChannelSearchPanel", () => ({ ScopedChannelSearchPanel: () => <Shown name="search results" /> }));
vi.mock("../../scopedSpaces/scopedChannelMessagesQuery", () => ({ loadScopedChannelMessages: async () => void mounts.list.push("group read") }));
vi.mock("../../scopedSpaces/scopedSearchQuery", () => ({
  scopedSearchKey: () => "", scopedSearchStore: { getState: () => ({ retain: () => () => undefined }) },
  searchScopedChannelMessages: vi.fn(), useScopedSearchQuery: () => null,
}));
vi.mock("../../messages/appearance/CanvasChatSurface", () => ({ CanvasChatSurface: ({ children }: { children: React.ReactNode }) => children }));
vi.mock("./WorkspaceSourceTools", () => ({ WorkspaceSourceInspector: ({ kind }: { kind: string }) => <Shown name={`shared ${kind}`} /> }));
vi.mock("./WorkspaceVoiceContent", () => ({ WorkspaceVoiceContent: () => null, WorkspaceShareContent: () => null }));
vi.mock("./WorkspaceSpaceContent", () => ({ WorkspaceSpaceContent: () => null }));
vi.mock("../../groups/groupData", () => ({
  useGroups: () => ({ loading: false, groups: [{ groupId: "9".repeat(64), name: "Plans", previewMembers: [] }] }),
}));
vi.mock("./useWorkspaceScopedData", () => ({
  useWorkspaceScopedData: () => ({
    spaceId: "9".repeat(64), channelId: "7".repeat(64), name: "Plans", localName: null, space: null, members: null, roles: null,
    list: null, channel: { channelId: "7".repeat(64), name: "chat" }, permissions: [], capabilities: {},
    group: { groupId: "9".repeat(64) }, groups: { loading: false, groups: [{ groupId: "9".repeat(64) }] },
    channels: { kind: "channels", channels: [{ channelId: "7".repeat(64), name: "chat" }] },
  }),
}));

const ACCOUNT = "a".repeat(64), PEER = "b".repeat(64), GROUP = "9".repeat(64);
const DM: RoomSource = { kind: "dm", peerId: PEER };
const CHAT: RoomSource = { kind: "group", groupId: GROUP, channelId: "7".repeat(64) };
const status = (seq: number, sessionOpen: boolean): ChatLockStatus => ({
  canLock: true, deviceAuth: false, appPassword: true, entryVisible: true, entryUnread: 0, codeSet: false,
  locked: [`dm:${PEER}`, `group:${GROUP}`] as ChatKey[], sessionOpen, seq,
});

let root: Root;
let container: ReturnType<ReturnType<typeof installMiniDom>["createElement"]>;
beforeEach(async () => {
  const document = installMiniDom();
  const { createRoot } = await import("react-dom/client");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container as unknown as Element);
  mounts.list = [];
  chatLockStore.setState({ status: status(1, false), session: null });
});
afterEach(async () => {
  await act(async () => root.unmount());
  chatLockStore.setState({ status: null, session: null });
  vi.unstubAllGlobals();
});

it.each([
  ["a direct chat", DM, "", "Aiko", "direct chat"],
  ["a group", CHAT, "", "Plans", "group chat"],
  ["a group with a search open", CHAT, "secret", "Plans", "search results"],
  ["a direct chat's files", { kind: "files", source: DM } as RoomSource, "", "Aiko", "shared files"],
  ["a group's pins", { kind: "pins", source: CHAT } as RoomSource, "", "Plans", "shared pins"],
])("shows %s only past the gate", async (_what, source, searchQuery, name, shown) => {
  await act(async () => root.render(
    <MemoryRouter><I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <RoomContent source={source} accountId={ACCOUNT} canonicalRevision={1} onSnapshot={() => undefined} focused
        contacts={[{ accountId: PEER, state: "accepted", profile: { displayName: "Aiko" } } as unknown as ContactSnapshot]}
        onClose={() => undefined} searchQuery={searchQuery} />
    </I18nProvider></MemoryRouter>,
  ));
  expect(container.textContent).toBe(`gate of ${name}`);
  expect(mounts.list).toEqual([]);
  await act(async () => chatLockStore.getState().applyStatus(status(2, true)));
  expect(container.textContent).toContain(shown);
  expect(mounts.list).toContain(shown);
  await act(async () => chatLockStore.getState().applyStatus(status(3, false)));
  expect(container.textContent).toBe(`gate of ${name}`);
});
