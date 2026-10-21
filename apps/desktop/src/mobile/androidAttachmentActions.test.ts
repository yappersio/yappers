import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const native = vi.hoisted(() => vi.fn());
vi.mock("../shared/platform/androidNative", () => ({ requestAndroidNative: native }));
vi.mock("../state/canonical/canonicalStore", () => ({ canonicalStore: { getState: () => ({ loadState: { kind: "ready", snapshot: { account: { state: "ready", accountId: "a" } } } }) } }));
vi.mock("../shared/ui/viewer/attachmentActions", () => ({ attachmentAccountIsCurrent: () => true }));
import { saveAndroidExport, saveViaAndroidPicker } from "./androidAttachmentActions";

const metadata = { fileName: "note.txt", mediaType: "text/plain", plaintextBytes: 4 };
describe("Android document save authorization order", () => {
  beforeEach(() => { vi.stubGlobal("navigator", { userAgent: "Android" }); native.mockReset(); });
  afterEach(() => vi.unstubAllGlobals());
  it("opens the picker before authenticated export, and reports only the written system URI", async () => {
    const order: string[] = [];
    native.mockImplementation(async (method: string, args: { prepareOnly?: boolean }) => {
      order.push(args.prepareOnly ? "picker" : method);
      return args.prepareOnly ? { destination: null, requestId: "r" } : { destination: "content://saved/file" };
    });
    const exportFile = vi.fn(async () => { order.push("authenticated-export"); return { destination: "/private/mobile-exports/nonce/note.txt" }; });
    expect(await saveAndroidExport(exportFile, metadata)).toEqual({ destination: "content://saved/file" });
    expect(order).toEqual(["picker", "authenticated-export", "files.save", "files.discard"]);
  });
  it("cancelled picker never decrypts or reports a save", async () => {
    native.mockResolvedValue({ destination: null, requestId: null });
    const exportFile = vi.fn();
    expect(await saveAndroidExport(exportFile, metadata)).toBeNull();
    expect(exportFile).not.toHaveBeenCalled();
  });
  it("target revoked while picker is open discards the owned document without export", async () => {
    let current = true;
    native.mockImplementation(async (_method: string, args: { prepareOnly?: boolean }) => {
      if (args.prepareOnly) { current = false; return { destination: null, requestId: "r" }; }
      return { destination: null };
    });
    const exportFile = vi.fn();
    await expect(saveAndroidExport(exportFile, metadata, () => current)).rejects.toMatchObject({ code: "attachment_save_intent_changed" });
    expect(exportFile).not.toHaveBeenCalled();
    expect(native).toHaveBeenLastCalledWith("files.discard", { requestId: "r" });
  });
  it("revocation during authenticated staging deletes staging and never writes to the system URI", async () => {
    let current = true;
    native.mockResolvedValue({ destination: null, requestId: "r" });
    const exportFile = vi.fn(async () => { current = false; return { destination: "/private/mobile-exports/nonce/note.txt" }; });
    await expect(saveAndroidExport(exportFile, metadata, () => current)).rejects.toMatchObject({ code: "attachment_save_intent_changed" });
    expect(native).toHaveBeenCalledTimes(2);
    expect(native).toHaveBeenLastCalledWith("files.discard", { requestId: "r", path: "/private/mobile-exports/nonce/note.txt" });
  });
});

describe("iOS document export", () => {
  beforeEach(() => { vi.stubGlobal("navigator", { userAgent: "iPhone" }); native.mockReset(); });
  afterEach(() => vi.unstubAllGlobals());
  it("uses the document export picker and returns the chosen file name", async () => {
    native.mockResolvedValueOnce({ requestId: "r" })
      .mockResolvedValueOnce({ destination: "words.txt", name: "words.txt" }).mockResolvedValueOnce({});
    const result = await saveViaAndroidPicker("words.txt", "text/plain", async () => ({ destination: "/private/words.txt" }));
    expect(native).toHaveBeenNthCalledWith(2, "files.export", { requestId: "r", path: "/private/words.txt" });
    expect(result).toEqual({ receipt: { destination: "words.txt" }, name: "words.txt" });
    expect(native).toHaveBeenLastCalledWith("files.discard", { requestId: "r", path: "/private/words.txt" });
  });
  it("cancels without a saved result and discards already-staged recovery words", async () => {
    native.mockResolvedValueOnce({ requestId: "r" }).mockResolvedValueOnce({ destination: null }).mockResolvedValueOnce({});
    expect(await saveViaAndroidPicker("words.txt", "text/plain", async () => ({ destination: "/private/words.txt" }))).toBeNull();
    expect(native).toHaveBeenLastCalledWith("files.discard", { requestId: "r", path: "/private/words.txt" });
  });
});
