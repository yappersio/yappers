// A forward ends with the lock of the chat it comes from: the picker closes at once, keeps nothing
// of the message, and a send under way goes to no further chat.

import { act } from "react";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { ChatLockStatus } from "../../bridge/chatLockBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { installMiniDom, type MiniElement } from "../../test/miniDom";
import { purgeChatLockTraces } from "../chatLock/chatLockPurge";
import { chatLockStore } from "../chatLock/chatLockStore";
import type { ChatKey } from "../groups/chatModel";
import { ForwardOwner } from "./ForwardOwner";
import { runForward } from "./forwardRun";
import { forwardStore, openForward, type ForwardOrigin } from "./forwardStore";

const world = vi.hoisted(() => ({ dialogs: [] as boolean[] }));
vi.mock("./forwardRun", () => ({ runForward: vi.fn() }));
vi.mock("../../bridge/notificationBridge", () => ({ clearSystemNotifications: vi.fn(async () => undefined) }));
vi.mock("../../bridge/scopedSpacesBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/scopedSpacesBridge")>()), scopedListSpaces: vi.fn(async () => ({ spaces: [] })),
}));
vi.mock("../groups/groupData", async (original) => ({
  ...(await original<typeof import("../groups/groupData")>()), useGroups: () => ({ groups: [], calls: {} }),
}));
vi.mock("../../shared/ui/overlay/HubDialog", () => ({
  HubDialog: ({ open, children, footer }: { open: boolean; children: React.ReactNode; footer: React.ReactNode }) => {
    world.dialogs.push(open);
    return <section>{children}{footer}</section>;
  },
}));
vi.mock("../../shared/ui/primitive/HubAvatar", () => ({ HubAvatar: () => null }));
vi.mock("../../shared/ui/primitive/HubSearchField", () => ({ HubSearchField: () => null }));
vi.mock("../../shared/ui/primitive/HubCheckbox", () => ({
  HubCheckbox: ({ label, onCheckedChange }: { label: React.ReactNode; onCheckedChange(next: boolean): void }) =>
    <button type="button" data-tick="" onClick={() => onCheckedChange(true)}>{label}</button>,
}));

const ACCOUNT = "a".repeat(64), PEER = "b".repeat(64), OTHER = "c".repeat(64), GROUP = "9".repeat(64);
const contact = (accountId: string, displayName: string) => ({ accountId, state: "accepted", profile: { displayName } });
const DM: ForwardOrigin = { kind: "dm", peerAccountId: PEER }, ROOM: ForwardOrigin = { kind: "channel", spaceId: GROUP, channelId: "7".repeat(64) };
const status = (seq: number, sessionOpen: boolean, locked: ChatKey[]): ChatLockStatus => ({
  canLock: true, deviceAuth: false, appPassword: true, entryVisible: true, entryUnread: 0, codeSet: false, locked, sessionOpen, seq,
});
const ask = (origin: ForwardOrigin) => act(async () =>
  openForward({ accountId: ACCOUNT, origin, payload: { text: "MARKER", files: [], sticker: null } }));
const lock = (locked: ChatKey[]) => act(async () => {
  chatLockStore.getState().applyStatus(status(2, false, locked));
  purgeChatLockTraces(ACCOUNT, new Set(locked));
});

let container: MiniElement;
let root: Root;
const before = canonicalStore.getState();
const ticks = () => container.elements().filter((element) => element.hasAttribute("data-tick"));

beforeEach(async () => {
  const document = installMiniDom();
  const { createRoot } = await import("react-dom/client");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container as unknown as Element);
  vi.mocked(runForward).mockReset().mockResolvedValue([]);
  canonicalStore.setState({ loadState: { kind: "ready", snapshot: { account: { state: "ready", accountId: ACCOUNT,
    contacts: [contact(PEER, "Aiko"), contact(OTHER, "Ken")] } } } } as never);
  chatLockStore.setState({ status: status(1, true, [`dm:${PEER}`, `group:${GROUP}`]), session: null });
  await act(async () => root.render(<I18nProvider initialPreference="en" systemLanguages={["en"]}><ForwardOwner /></I18nProvider>));
});
afterEach(async () => {
  await act(async () => root.unmount());
  forwardStore.setState({ request: null });
  canonicalStore.setState(before, true);
  chatLockStore.setState({ status: null, session: null });
  vi.unstubAllGlobals();
});

it.each([["a direct chat", DM], ["a group", ROOM]])("closes the picker of %s and keeps nothing of it", async (_name, origin) => {
  await ask(origin);
  expect(ticks().length).toBeGreaterThan(0);
  await lock([`dm:${PEER}`, `group:${GROUP}`]);
  expect(container.textContent).toBe("");
  expect(forwardStore.getState().request).toBeNull();
  // A download that had to come first and ends after the lock opens no picker either.
  await ask(origin);
  expect(container.textContent).toBe("");
});

it("tells a send under way to stop", async () => {
  await ask(DM);
  let going!: () => boolean;
  vi.mocked(runForward).mockImplementation((_payload, _targets, asked) => { going = asked!; return new Promise(() => undefined); });
  await act(async () => ticks()[0]!.click());
  await act(async () => container.elements().filter((element) => element.tagName === "BUTTON").at(-1)!.click());
  expect(going()).toBe(true);
  await lock([`dm:${PEER}`]);
  expect(going()).toBe(false);
});

it("takes a chat that locks out of another chat's picker", async () => {
  await ask({ kind: "dm", peerAccountId: OTHER });
  expect(container.textContent).toContain("Aiko");
  await lock([`dm:${PEER}`]);
  expect(container.textContent).not.toContain("Aiko");
  expect(forwardStore.getState().request).not.toBeNull();
});
