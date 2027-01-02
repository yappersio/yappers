import { act } from "react";
import { afterEach, expect, it, vi } from "vitest";

import { onStopAttachmentPlayback } from "../../shared/ui/viewer/attachmentPlayback";
import { installMiniDom } from "../../test/miniDom";
import { useCoverApp } from "./useLockEffects";

vi.mock("./lockDom", () => ({ LOCK_ROOT_ID: "lock", coverApp: () => () => undefined, closeLayersWhileLocked: () => () => undefined }));

afterEach(() => vi.unstubAllGlobals());

it("stops the attachments that play as the app is covered, and only then", async () => {
  const document = installMiniDom();
  vi.stubGlobal("HTMLElement", class {});
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(document.createElement("div") as unknown as Element);
  const stopped = vi.fn();
  const forget = onStopAttachmentPlayback(stopped);
  function Cover({ covered }: { covered: boolean }) { useCoverApp(covered); return null; }
  await act(async () => root.render(<Cover covered={false} />));
  expect(stopped).not.toHaveBeenCalled();
  await act(async () => root.render(<Cover covered />));
  expect(stopped).toHaveBeenCalledTimes(1);
  forget();
  await act(async () => root.unmount());
});
