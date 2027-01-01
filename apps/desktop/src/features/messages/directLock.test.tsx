// A direct chat's own page across its lock: a panel that stood over the chat goes with it and does
// not come back by itself once the gate passes. The route is the real one; what it draws is scripted.

import { act } from "react";
import type { Root } from "react-dom/client";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { ContextColumnContext, type ContextColumnControl } from "../../app/shell/RegionSlots";
import type { ContactSnapshot } from "../../bridge/backend";
import type { ChatLockStatus } from "../../bridge/chatLockBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { createDefaultUiLayout } from "../../state/layout/schema";
import { uiLayoutStore } from "../../state/layout/uiLayoutStore";
import { installMiniDom } from "../../test/miniDom";
import { chatLockStore } from "../chatLock/chatLockStore";
import { MessagesRoute } from "./MessagesRoute";

const world = vi.hoisted(() => ({ mobile: false, header: null as { onToggleShared(): void; onTogglePins(): void } | null }));
vi.mock("../../shared/platform/mobileRuntime", async (original) => ({
  ...(await original<typeof import("../../shared/platform/mobileRuntime")>()), isMobileRuntime: () => world.mobile,
}));
vi.mock("../../app/shell/shortcuts", async (original) => ({
  ...(await original<typeof import("../../app/shell/shortcuts")>()), registerShortcut: () => () => undefined,
}));
vi.mock("./ConversationHeader", () => ({
  ConversationHeader: (props: { onToggleShared(): void; onTogglePins(): void }) => { world.header = props; return null; },
}));
vi.mock("./ConversationPanel", () => ({ ConversationPanel: () => <i>chat</i> }));
vi.mock("./ConversationProfileDrawer", () => ({ ConversationProfileDrawer: () => <i>profile</i> }));
vi.mock("./MessagesNav", () => ({ MessagesNav: () => null }));
vi.mock("./calls/DmCallStage", () => ({ DmCallStageSlot: () => null }));
vi.mock("./historyRequest/HistoryRequestDialogHost", () => ({ HistoryRequestDialogHost: () => null }));
vi.mock("./sharedContent/DmSharedContent", () => ({ DmSharedContent: () => <i>shared files</i> }));
vi.mock("../scopedSpaces/ScopedPinnedPanel", () => ({ ScopedPinnedPanel: () => <i>pins</i> }));
vi.mock("../chatLock/LockedChatGate", () => ({ LockedChatGate: () => <i>gate</i> }));

const ACCOUNT = "a".repeat(64), PEER = "b".repeat(64);
const FRIEND = { accountId: PEER, state: "accepted", profile: { displayName: "Aiko" } } as unknown as ContactSnapshot;
const status = (seq: number, sessionOpen: boolean): ChatLockStatus => ({
  canLock: true, deviceAuth: false, appPassword: true, entryVisible: true, entryUnread: 0, codeSet: false,
  locked: [`dm:${PEER}`], sessionOpen, seq,
});

let root: Root;
let container: ReturnType<ReturnType<typeof installMiniDom>["createElement"]>;
let shown: boolean;
const hide = vi.fn(() => { shown = false; });
const saved = uiLayoutStore.getState().document;

async function draw() {
  const column: ContextColumnControl = { mode: "overlay", suspended: false, shown, hide, reveal: () => { shown = true; } };
  await act(async () => root.render(
    <MemoryRouter initialEntries={[`/messages/classic/${PEER}`]}>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ContextColumnContext.Provider value={column}>
          <Routes><Route path="/messages/classic/:peerAccountId" element={
            <MessagesRoute view="classic" accountId={ACCOUNT} contacts={[FRIEND]} canonicalRevision={1} onSnapshot={() => undefined} />} /></Routes>
        </ContextColumnContext.Provider>
      </I18nProvider>
    </MemoryRouter>,
  ));
}
const apply = (seq: number, open: boolean) => act(async () => chatLockStore.getState().applyStatus(status(seq, open)));

beforeEach(async () => {
  const document = installMiniDom();
  const { createRoot } = await import("react-dom/client");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container as unknown as Element);
  world.mobile = false;
  shown = true;
  hide.mockClear();
  uiLayoutStore.setState({ document: createDefaultUiLayout(ACCOUNT) });
  chatLockStore.setState({ status: status(1, true), session: null });
});
afterEach(async () => {
  await act(async () => root.unmount());
  uiLayoutStore.setState({ document: saved });
  chatLockStore.setState({ status: null, session: null });
  vi.unstubAllGlobals();
});

it.each([["onToggleShared", "shared files"], ["onTogglePins", "pins"]] as const)(
  "drops the panel %s opened with the chat, and comes back to the profile", async (open, panel) => {
    await draw();
    await act(async () => world.header![open]());
    expect(container.textContent).toContain(panel);
    await apply(2, false);
    expect(container.textContent).toBe("gate");
    await apply(3, true);
    expect(container.textContent).toContain("chat");
    expect(container.textContent).toContain("profile");
    expect(container.textContent).not.toContain(panel);
    expect(hide).not.toHaveBeenCalled();
  });

it("closes a phone's drawer with the chat", async () => {
  world.mobile = true;
  await draw();
  await apply(2, false);
  expect(hide).toHaveBeenCalledTimes(1);
});
