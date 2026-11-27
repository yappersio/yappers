import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  gifProviderKeyClear,
  gifProviderKeyPresence,
  gifProviderKeySet,
  gifProviderKeyTest,
} from "../../bridge/gifProviderBridge";
import { gifKeyPresent, useGifKeyPresence } from "./gifKeyPresenceStore";

vi.mock("../../bridge/gifProviderBridge", () => ({
  gifProviderKeyPresence: vi.fn(),
  gifProviderKeySet: vi.fn(),
  gifProviderKeyClear: vi.fn(),
  gifProviderKeyTest: vi.fn(),
}));

describe("the GIF key presence store", () => {
  beforeEach(() => {
    useGifKeyPresence.getState().reset();
    vi.mocked(gifProviderKeyPresence).mockReset();
    vi.mocked(gifProviderKeySet).mockReset();
    vi.mocked(gifProviderKeyClear).mockReset();
    vi.mocked(gifProviderKeyTest).mockReset();
  });

  it("reads whether this account has a saved key", async () => {
    vi.mocked(gifProviderKeyPresence).mockResolvedValue(true);
    expect(await useGifKeyPresence.getState().refresh("giphy")).toBe(true);
    expect(gifKeyPresent(useGifKeyPresence.getState().present, "giphy")).toBe(true);
    expect(gifKeyPresent(useGifKeyPresence.getState().present, "other")).toBe(false);
  });

  it("counts a failed read as no key", async () => {
    vi.mocked(gifProviderKeyPresence).mockRejectedValue(new Error("offline"));
    expect(await useGifKeyPresence.getState().refresh("giphy")).toBe(false);
    expect(gifKeyPresent(useGifKeyPresence.getState().present, "giphy")).toBe(false);
  });

  it("saves a key only after one working test call", async () => {
    vi.mocked(gifProviderKeyTest).mockResolvedValue("ok");
    vi.mocked(gifProviderKeySet).mockResolvedValue(undefined);
    expect(await useGifKeyPresence.getState().testAndSave("giphy", " good-key ")).toBe("ok");
    expect(gifProviderKeyTest).toHaveBeenCalledWith("giphy", " good-key ");
    expect(gifProviderKeySet).toHaveBeenCalledWith("giphy", " good-key ");
    expect(gifKeyPresent(useGifKeyPresence.getState().present, "giphy")).toBe(true);
  });

  it("leaves a rejected key unsaved", async () => {
    vi.mocked(gifProviderKeyTest).mockResolvedValue("invalid");
    expect(await useGifKeyPresence.getState().testAndSave("giphy", "bad")).toBe("invalid");
    expect(gifProviderKeySet).not.toHaveBeenCalled();
    expect(gifKeyPresent(useGifKeyPresence.getState().present, "giphy")).toBe(false);
  });

  it("removes the key and turns the GIF tab's presence off", async () => {
    useGifKeyPresence.getState().setPresent("giphy", true);
    vi.mocked(gifProviderKeyClear).mockResolvedValue(undefined);
    await useGifKeyPresence.getState().remove("giphy");
    expect(gifProviderKeyClear).toHaveBeenCalledWith("giphy");
    expect(gifKeyPresent(useGifKeyPresence.getState().present, "giphy")).toBe(false);
  });
});
