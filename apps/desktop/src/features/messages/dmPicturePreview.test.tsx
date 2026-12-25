// A received picture's preview is its automatic download (owner's report, 0.0.4: a friend's picture
// showed an ordinary download row for as long as the chat was open, and its preview only after the
// chat was opened again and the row pressed). Here the real tile, preview loader and transfer store
// run over a scripted app: whichever way the file arrives, its preview appears where the tile stands.

import type { ReactElement } from "react";
import { act } from "react";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { dmCancelAttachmentWait, dmFetchAttachment, type DmAttachmentSnapshot } from "../../bridge/dmAttachmentsBridge";
import { attachmentDownloadProgress } from "../../bridge/downloadsBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { installMiniDom, type MiniElement } from "../../test/miniDom";
import { downloadsStore } from "../downloads/downloadsStore";
import { conversationQueryAdapter } from "./ConversationQueryAdapter";
import { dmTransfers } from "./dmAttachmentStore";
import { DmAttachmentView } from "./DmAttachmentView";

const world = vi.hoisted(() => ({ photos: true }));

vi.mock("../../bridge/dmAttachmentsBridge", () => ({
  DM_FETCH_CANCELLED_CODE: "attachment_fetch_cancelled", previewDmAttachment: vi.fn(), dmFetchAttachment: vi.fn(),
  dmCancelAttachmentFetch: vi.fn(), dmCancelAttachmentWait: vi.fn(), dmExportAttachment: vi.fn(),
}));
vi.mock("../../bridge/backend", async (original) => ({
  ...(await original<typeof import("../../bridge/backend")>()), getConversationPageAround: vi.fn(async () => ({ messages: [] })),
}));
vi.mock("../../bridge/downloadsBridge", () => ({ attachmentDownloadProgress: vi.fn(async () => []) }));
vi.mock("./ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { refreshNewest: vi.fn(async () => true), refreshAfterChange: vi.fn(async () => true) },
}));
// The app's own small copy of the picture, which exists only while the file is on this device.
vi.mock("../../shared/ui/viewer/attachmentImageLoader", () => ({
  loadStoredAttachmentImage: vi.fn(async () => "data:image/png;base64,AAAA"),
}));
vi.mock("../../state/session/currentSession", async (original) => ({
  ...(await original<typeof import("../../state/session/currentSession")>()),
  useCurrentSession: () => SESSION,
}));
vi.mock("../../shared/files/localDownloadChoices", () => ({ permitsAutomaticDownload: () => true }));
vi.mock("../../shared/files/autoDownloadPolicy", () => ({
  canAutomaticallyDownloadPhoto: (trusted: boolean) => world.photos && trusted, subscribeAutoDownloadPolicy: () => () => undefined,
}));
vi.mock("../../shared/ui/viewer/useAttachmentSafety", () => ({
  useAttachmentSafety: () => null, useAttachmentActionTarget: () => TARGET,
}));

const SESSION = { accountId: "a".repeat(64), localDeviceId: "1".repeat(32), localDeviceGeneration: 1, current: () => true };
const TARGET = { key: "picture", isCurrent: () => true };
const PICTURE = { contentId: "c".repeat(64), fileName: "beach.png", mediaType: "image/png", plaintextBytes: 2_000,
  failure: null, fetchCancelId: null, wait: null };
const page = (state: DmAttachmentSnapshot["state"], more: Partial<DmAttachmentSnapshot> = {}): DmAttachmentSnapshot =>
  ({ ...PICTURE, state, ...(state === "waiting" ? { wait: { receivedBytes: 0, retrying: false } } : {}), ...more });

let document: ReturnType<typeof installMiniDom>;
let createRoot: (container: Element) => Root;
const mounted: Root[] = [];

/** One card of the picture, as one chat shows it; `show` is the page being read again. */
async function card(file: DmAttachmentSnapshot, props: { deliveryId?: string; friend?: boolean } = {}) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container as unknown as Element);
  mounted.push(root);
  const view = (shown: DmAttachmentSnapshot): ReactElement => (
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <DmAttachmentView accountId={SESSION.accountId} peerAccountId={"b".repeat(64)} deliveryId={props.deliveryId ?? "d".repeat(32)}
        attachment={shown} peerName="Hiroto" friend={props.friend ?? true} />
    </I18nProvider>
  );
  const show = (shown: DmAttachmentSnapshot) => act(async () => root.render(view(shown)));
  await show(file);
  const button = (label: string): MiniElement | undefined =>
    container.elements().find((element) => element.tagName === "BUTTON" && element.getAttribute("aria-label") === label);
  return {
    show,
    button,
    press: (label: string) => act(async () => button(label)!.click()),
    text: () => container.textContent,
    previewed: () => container.elements().some((element) => element.tagName === "IMG" && element.getAttribute("src") !== null),
    close: () => act(async () => { root.unmount(); mounted.splice(mounted.indexOf(root), 1); }),
  };
}

/** The app's answers to the fetches it was asked for, in turn. */
function fetches() {
  const calls: { purpose: string; answer(response: { fetched: boolean; waiting: boolean }): Promise<void> }[] = [];
  vi.mocked(dmFetchAttachment).mockImplementation((_peer, _delivery, _content, purpose) => new Promise((resolve) => {
    calls.push({ purpose, answer: (response) => act(async () => resolve(response)) });
  }));
  return calls;
}
const HERE = { fetched: true, waiting: false };
const WAITS = { fetched: false, waiting: true };

beforeEach(async () => {
  world.photos = true;
  document = installMiniDom();
  ({ createRoot } = await import("react-dom/client"));
  vi.mocked(dmFetchAttachment).mockReset();
  dmTransfers.store.setState({ transfers: new Map() });
  downloadsStore.setState({ entries: [] });
});
afterEach(async () => {
  for (const root of mounted.splice(0)) await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

it("shows the picture once its first automatic download brought it", async () => {
  const calls = fetches();
  const tile = await card(page("not_downloaded"));
  expect(calls.map((call) => call.purpose)).toEqual(["automatic"]);
  expect(tile.previewed()).toBe(false);
  await calls[0]!.answer(HERE);
  expect(tile.previewed()).toBe(true);
});

it("says whom it waits for when no device could serve it, and fills in when the app fetched it by itself", async () => {
  const calls = fetches();
  const tile = await card(page("not_downloaded"));
  await calls[0]!.answer(WAITS);
  await tile.show(page("waiting"));
  expect(tile.text()).toContain("Waiting for Hiroto");
  expect(tile.button("Download")).toBeUndefined();
  // The app's retry starts, brings bytes, fails, and starts again: the tile asks for nothing itself.
  vi.mocked(attachmentDownloadProgress).mockResolvedValue([{ kind: "dm", id: PICTURE.contentId, receivedBytes: 500, totalBytes: 1_000 }]);
  await tile.show(page("waiting", { wait: { receivedBytes: 0, retrying: true } }));
  expect(tile.text()).toContain("50%");
  await tile.show(page("waiting", { wait: { receivedBytes: 500, retrying: false } }));
  expect(tile.text()).toContain("Waiting for Hiroto");
  expect(calls).toHaveLength(1);
  await tile.show(page("available"));
  expect(tile.previewed()).toBe(true);
  expect(tile.text()).not.toContain("Waiting");
});

it("tries at once when pressed while it waits, and shows the picture that try brought", async () => {
  const calls = fetches();
  const tile = await card(page("waiting"));
  expect(calls).toHaveLength(0);
  await tile.press("Try again");
  expect(calls.map((call) => call.purpose)).toEqual(["manual"]);
  await calls[0]!.answer(HERE);
  expect(tile.previewed()).toBe(true);
});

it("shows the picture another card of the same file brought", async () => {
  const calls = fetches();
  const tile = await card(page("waiting"));
  const other = await card(page("waiting"), { deliveryId: "e".repeat(32) });
  await other.press("Try again");
  await calls[0]!.answer(HERE);
  expect(other.previewed()).toBe(true);
  expect(tile.previewed()).toBe(true);
});

it("shows the picture an own device brought, whether the tile had tried, waits or was stopped", async () => {
  fetches();
  for (const state of ["not_downloaded", "waiting", "downloading"] as const) {
    const tile = await card(page(state));
    await tile.show(page("available"));
    expect(tile.previewed(), state).toBe(true);
    await tile.close();
    dmTransfers.store.setState({ transfers: new Map() });
    downloadsStore.setState({ entries: [] });
  }
});

it("ends with the picture when the chat is closed and opened again while the first download runs", async () => {
  const calls = fetches();
  const first = await card(page("not_downloaded"));
  await first.close();
  const again = await card(page("downloading"));
  expect(calls).toHaveLength(1);
  await calls[0]!.answer(HERE);
  expect(again.previewed()).toBe(true);
});

it("ends with the picture when that first download found no device and the app fetched it later", async () => {
  const calls = fetches();
  const first = await card(page("not_downloaded"));
  await first.close();
  const again = await card(page("downloading"));
  let read = () => {};
  vi.mocked(conversationQueryAdapter.refreshAfterChange).mockReturnValueOnce(new Promise((resolve) => { read = () => resolve(true); }));
  await calls[0]!.answer(WAITS);
  expect(again.text()).toContain("Waiting for Hiroto");
  await again.show(page("waiting"));
  await act(async () => read());
  expect(again.text()).toContain("Waiting for Hiroto");
  await again.show(page("available"));
  expect(calls).toHaveLength(1);
  expect(again.previewed()).toBe(true);
});

it("stops waiting on Cancel and stays a download the reader may ask for", async () => {
  const calls = fetches();
  vi.mocked(dmCancelAttachmentWait).mockResolvedValue(true);
  const tile = await card(page("waiting"));
  await tile.press("Cancel download");
  await tile.show(page("not_downloaded"));
  expect(tile.button("Download")).toBeDefined();
  await tile.close();
  // Neither does the next opening of the chat bring it back.
  const again = await card(page("not_downloaded"));
  expect(calls).toHaveLength(0);
  await again.press("Download");
  await calls[0]!.answer(HERE);
  expect(again.previewed()).toBe(true);
});

it("leaves files that never load by themselves as they are", async () => {
  const calls = fetches();
  for (const file of [
    { fileName: "clip.mp4", mediaType: "video/mp4" }, { fileName: "report.pdf", mediaType: "application/pdf" },
    { plaintextBytes: 9 * 1024 * 1024 },
  ]) await card(page("not_downloaded", file));
  await card(page("not_downloaded"), { friend: false });
  world.photos = false;
  await card(page("not_downloaded"));
  expect(calls).toHaveLength(0);
});
