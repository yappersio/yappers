// What a Space picture's viewer offers while the picture is not on this device: its download, a try
// again, and a stop. The card and its viewer's actions are the real ones; the viewer's window is not.

import { act } from "react";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { scopedCancelAttachmentWait, scopedFetchAttachment } from "../../bridge/scopedAttachmentsBridge";
import type { ScopedMessageAttachment } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import type { AttachmentViewerProps } from "../../shared/ui/viewer/AttachmentViewer";
import { renderAttachments } from "../../shared/ui/viewer/AttachmentGrid";
import { installMiniDom, type MiniElement } from "../../test/miniDom";
import { downloadsStore } from "../downloads/downloadsStore";
import { ScopedMessageAttachmentView } from "./ScopedMessageAttachmentView";

const world = vi.hoisted(() => ({ viewer: null as AttachmentViewerProps | null }));
vi.mock("../../shared/ui/viewer/AttachmentViewer", () => ({
  AttachmentViewer: (props: AttachmentViewerProps) => { if (props.open) world.viewer = props; return null; },
}));
vi.mock("../../bridge/scopedAttachmentsBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/scopedAttachmentsBridge")>()),
  scopedFetchAttachment: vi.fn(), scopedCancelAttachmentWait: vi.fn(async () => undefined),
}));
vi.mock("../../bridge/downloadsBridge", () => ({ attachmentDownloadProgress: vi.fn(async () => []) }));
vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));
vi.mock("../../shared/ui/viewer/attachmentImageLoader", () => ({ loadStoredAttachmentImage: vi.fn(async () => null) }));
vi.mock("../../shared/files/autoDownloadPolicy", () => ({
  canAutomaticallyDownloadPhoto: () => false, subscribeAutoDownloadPolicy: () => () => undefined,
}));
vi.mock("../../shared/ui/viewer/useAttachmentSafety", () => ({
  useAttachmentSafety: () => null, useAttachmentActionTarget: () => ({ key: "picture", isCurrent: () => true }),
}));
vi.mock("./attachmentWaitCause", () => ({ useAttachmentWaitCause: () => ({ cause: "holders", retryHelps: true }) }));

const picture = (index: number, state: ScopedMessageAttachment["state"]): ScopedMessageAttachment => ({
  originOperationId: String(index).repeat(64), fileName: `photo-${index}.png`, mediaType: "image/png",
  ciphertextBytes: 2_100, plaintextBytes: 2_000, state,
});
let container: MiniElement;
let root: Root;
const draw = (fifth: ScopedMessageAttachment["state"]) => act(async () => root.render(
  <I18nProvider initialPreference="en" systemLanguages={["en"]}>
    {renderAttachments([1, 2, 3, 4, 5].map((index) => picture(index, index === 5 ? fifth : "not_downloaded")), (file) => (
      <ScopedMessageAttachmentView key={file.originOperationId} accountId={"a".repeat(64)} spaceId={"b".repeat(64)}
        channelId={"c".repeat(64)} createOperationId={"d".repeat(64)} attachment={file} channelName="general" />))}
  </I18nProvider>,
));

beforeEach(async () => {
  const document = installMiniDom();
  const { createRoot } = await import("react-dom/client");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container as unknown as Element);
  world.viewer = null;
  downloadsStore.setState({ entries: [] });
  vi.mocked(scopedFetchAttachment).mockReset();
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

it("downloads, retries and stops the fifth picture from the viewer", async () => {
  await draw("not_downloaded");
  await act(async () => container.elements().find((element) => element.getAttribute("data-part") === "more")!.click());
  await act(async () => world.viewer!.gallery!.onNext!());
  expect(world.viewer!.source.fileName).toBe("photo-5.png");
  expect(scopedFetchAttachment).not.toHaveBeenCalled();

  vi.mocked(scopedFetchAttachment).mockRejectedValueOnce({ code: "network_unavailable" });
  await act(async () => world.viewer!.transfer!.download!.onPress());
  expect(vi.mocked(scopedFetchAttachment).mock.calls[0]!.slice(3, 5)).toEqual(["5".repeat(64), "manual"]);
  expect(world.viewer!.transfer).toMatchObject({ tone: "danger", download: { label: "Retry" } });

  vi.mocked(scopedFetchAttachment).mockReturnValueOnce(new Promise(() => undefined));
  await act(async () => world.viewer!.transfer!.download!.onPress());
  expect(world.viewer!.transfer).toMatchObject({ cancel: { label: "Cancel download" } });
  expect(world.viewer!.transfer!.download).toBeUndefined();

  downloadsStore.setState({ entries: [] });
  await draw("waiting");
  expect(world.viewer!.transfer).toMatchObject({ download: { label: "Retry" }, cancel: { label: "Cancel download" } });
  await act(async () => world.viewer!.transfer!.cancel!.onPress());
  expect(scopedCancelAttachmentWait).toHaveBeenCalledTimes(1);
  await draw("available");
  expect(world.viewer!.transfer).toBeUndefined();
});
