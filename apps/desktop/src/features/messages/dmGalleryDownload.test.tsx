// A picture past the grid's four tiles has no card to press: the viewer, reached by stepping through
// the gallery, downloads it, tries again and stops, and never by itself.

import { act } from "react";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { dmCancelAttachmentWait, dmFetchAttachment, type DmAttachmentSnapshot } from "../../bridge/dmAttachmentsBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import type { AttachmentViewerProps } from "../../shared/ui/viewer/AttachmentViewer";
import { renderAttachments } from "../../shared/ui/viewer/AttachmentGrid";
import { installMiniDom, type MiniElement } from "../../test/miniDom";
import { downloadsStore } from "../downloads/downloadsStore";
import { dmTransfers } from "./dmAttachmentStore";
import { DmAttachmentView } from "./DmAttachmentView";

const world = vi.hoisted(() => ({ viewer: null as AttachmentViewerProps | null }));
vi.mock("../../shared/ui/viewer/AttachmentViewer", () => ({
  AttachmentViewer: (props: AttachmentViewerProps) => { if (props.open) world.viewer = props; return null; },
}));
vi.mock("../../bridge/dmAttachmentsBridge", () => ({
  DM_FETCH_CANCELLED_CODE: "attachment_fetch_cancelled", previewDmAttachment: vi.fn(), dmFetchAttachment: vi.fn(),
  dmCancelAttachmentFetch: vi.fn(), dmCancelAttachmentWait: vi.fn(async () => true), dmExportAttachment: vi.fn(),
}));
vi.mock("../../bridge/backend", async (original) => ({
  ...(await original<typeof import("../../bridge/backend")>()), getConversationPageAround: vi.fn(async () => ({ messages: [] })),
}));
vi.mock("../../bridge/downloadsBridge", () => ({ attachmentDownloadProgress: vi.fn(async () => []) }));
vi.mock("./ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { refreshNewest: vi.fn(async () => true), refreshAfterChange: vi.fn(async () => true) },
}));
vi.mock("../../shared/ui/viewer/attachmentImageLoader", () => ({ loadStoredAttachmentImage: vi.fn(async () => null) }));
vi.mock("../../shared/files/autoDownloadPolicy", () => ({
  canAutomaticallyDownloadPhoto: () => false, subscribeAutoDownloadPolicy: () => () => undefined,
}));
vi.mock("../../shared/ui/viewer/useAttachmentSafety", () => ({
  useAttachmentSafety: () => null, useAttachmentActionTarget: () => ({ key: "picture", isCurrent: () => true }),
}));

const picture = (index: number, state: DmAttachmentSnapshot["state"]): DmAttachmentSnapshot => ({
  contentId: String(index).repeat(64), fileName: `photo-${index}.png`, mediaType: "image/png", plaintextBytes: 2_000,
  state, failure: null, fetchCancelId: null, wait: state === "waiting" ? { receivedBytes: 0, retrying: false } : null,
});
let container: MiniElement;
let root: Root;
const draw = (sixth: DmAttachmentSnapshot["state"] = "not_downloaded") => act(async () => root.render(
  <I18nProvider initialPreference="en" systemLanguages={["en"]}>
    {renderAttachments([1, 2, 3, 4, 5, 6].map((index) => picture(index, index === 6 ? sixth : "not_downloaded")), (file) => (
      <DmAttachmentView key={file.contentId} accountId={"a".repeat(64)} peerAccountId={"b".repeat(64)} deliveryId={"d".repeat(32)}
        attachment={file} peerName="Hiroto" />))}
  </I18nProvider>,
));

beforeEach(async () => {
  const document = installMiniDom();
  const { createRoot } = await import("react-dom/client");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container as unknown as Element);
  world.viewer = null;
  dmTransfers.store.setState({ transfers: new Map() });
  downloadsStore.setState({ entries: [] });
  vi.mocked(dmFetchAttachment).mockReset();
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

it("downloads, retries and stops the sixth picture from the viewer", async () => {
  await draw();
  await act(async () => container.elements().find((element) => element.getAttribute("data-part") === "more")!.click());
  for (let step = 0; step < 2; step += 1) await act(async () => world.viewer!.gallery!.onNext!());
  expect(world.viewer!.source.fileName).toBe("photo-6.png");
  // The policy says never, and stepping through the gallery is no press of Download.
  expect(dmFetchAttachment).not.toHaveBeenCalled();
  expect(world.viewer!.transfer).toMatchObject({ download: { label: "Download" }, cancel: undefined });

  vi.mocked(dmFetchAttachment).mockRejectedValueOnce({ code: "network_unavailable" });
  await act(async () => world.viewer!.transfer!.download!.onPress());
  expect(vi.mocked(dmFetchAttachment).mock.calls[0]!.slice(2, 4)).toEqual(["6".repeat(64), "manual"]);
  expect(world.viewer!.transfer).toMatchObject({ tone: "danger", download: { label: "Try again" } });

  let answer!: (response: { fetched: boolean; waiting: boolean }) => void;
  vi.mocked(dmFetchAttachment).mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
  await act(async () => world.viewer!.transfer!.download!.onPress());
  expect(world.viewer!.transfer).toMatchObject({ message: "Downloading…", download: undefined, cancel: { label: "Cancel download" } });

  await act(async () => answer({ fetched: false, waiting: true }));
  await draw("waiting");
  expect(world.viewer!.transfer).toMatchObject({ cancel: { label: "Cancel download" }, download: { label: "Try again" } });
  expect(world.viewer!.transfer!.message).toContain("Hiroto");
  await act(async () => world.viewer!.transfer!.cancel!.onPress());
  expect(dmCancelAttachmentWait).toHaveBeenCalledTimes(1);

  await draw("available");
  expect(world.viewer!.transfer).toBeUndefined();
});
