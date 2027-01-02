// An app room's first read: a failure says so with a Retry, and answers that overlap keep their order.

import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, expect, it, vi } from "vitest";

import { webxdcAppRoom, type WebxdcAppRoom as AppRoom } from "../../bridge/webxdcBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { appRoomKey, refreshAppRoom, retryAppRoom, webxdcStore } from "./webxdcStore";

vi.mock("../../bridge/webxdcBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/webxdcBridge")>()), webxdcAppRoom: vi.fn(),
}));
// A static render reads a store's first state; this one reads what the store holds now.
vi.mock("zustand", async (original) => ({
  ...(await original<typeof import("zustand")>()),
  useStore: (store: { getState(): unknown }, select: (value: unknown) => unknown = (value) => value) => select(store.getState()),
}));

const { WebxdcAppRoom } = await import("./WebxdcAppRoom");
const ROOM = "a".repeat(64), CHANNEL = "b".repeat(64), KEY = appRoomKey(ROOM, CHANNEL);
const answer = (canInstall: boolean) => ({ pin: null, canInstall }) as unknown as AppRoom;
const draw = () => renderToStaticMarkup(
  <I18nProvider initialPreference="en" systemLanguages={["en"]}>
    <WebxdcAppRoom roomId={ROOM} channelId={CHANNEL} channelName="games" selfName="Me" nameOf={() => ""} version={1} chat={null} />
  </I18nProvider>,
);
/** The host's answers, settled by hand. */
function reads() {
  const calls: { resolve(room: AppRoom): void; reject(error: unknown): void }[] = [];
  vi.mocked(webxdcAppRoom).mockReset().mockImplementation(() => new Promise((resolve, reject) => { calls.push({ resolve, reject }); }));
  return calls;
}

beforeEach(() => webxdcStore.setState({ ...webxdcStore.getInitialState(), accountId: "c".repeat(64), available: true }, true));

it("shows a failed first read with Retry, which loads the room", async () => {
  const calls = reads();
  const first = refreshAppRoom(ROOM, CHANNEL);
  expect(byRole(draw(), "button", "Retry")).toBeNull();
  calls[0]!.reject({ code: "store_unavailable" });
  await first;
  expect(draw()).toContain("Couldn&#x27;t load this room");
  expect(byRole(draw(), "button", "Retry")).not.toBeNull();
  retryAppRoom(ROOM, CHANNEL);
  expect(byRole(draw(), "button", "Retry")).toBeNull();
  calls[1]!.resolve(answer(false));
  await vi.waitFor(() => expect(draw()).toContain("No app in this room yet"));
});

it("keeps the newest answer when an older one lands after it, and a shown room when a later read fails", async () => {
  const calls = reads();
  const older = refreshAppRoom(ROOM, CHANNEL), newer = refreshAppRoom(ROOM, CHANNEL);
  calls[1]!.resolve(answer(true));
  await newer;
  calls[0]!.resolve(answer(false));
  await older;
  expect(webxdcStore.getState().appRooms.get(KEY)?.canInstall).toBe(true);
  const failing = refreshAppRoom(ROOM, CHANNEL);
  calls[2]!.reject({ code: "store_unavailable" });
  await failing;
  expect(webxdcStore.getState().appRooms.get(KEY)?.canInstall).toBe(true);
  expect(webxdcStore.getState().appRoomErrors.size).toBe(0);
});

it("does not call a room failed while a newer read still runs", async () => {
  const calls = reads();
  const older = refreshAppRoom(ROOM, CHANNEL);
  void refreshAppRoom(ROOM, CHANNEL);
  calls[0]!.reject({ code: "store_unavailable" });
  await older;
  expect(webxdcStore.getState().appRoomErrors.size).toBe(0);
});
