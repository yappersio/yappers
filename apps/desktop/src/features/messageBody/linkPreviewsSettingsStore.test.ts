import { describe, expect, it, vi } from "vitest";

import { createLinkPreviewsStore } from "./linkPreviewsSettingsStore";

const standard = { previews: true, choice: null, allowed: true };
const privateMode = { previews: false, choice: null, allowed: false };

describe("the host's link preview setting", () => {
  it("reads once and keeps the host's answer", async () => {
    const read = vi.fn().mockResolvedValue(standard);
    const store = createLinkPreviewsStore(read);
    expect(store.getState().setting).toBeNull();
    await Promise.all([store.getState().load(), store.getState().load()]);
    expect(read).toHaveBeenCalledTimes(1);
    expect(store.getState().setting).toEqual(standard);
    expect(store.getState().loading).toBe(false);
  });

  it("keeps Private mode's allowed:false answer", async () => {
    const store = createLinkPreviewsStore(vi.fn().mockResolvedValue(privateMode));
    await store.getState().load();
    expect(store.getState().setting).toEqual(privateMode);
  });

  it("writes the choice through the host", async () => {
    const write = vi.fn().mockResolvedValue({ ...standard, previews: false, choice: false });
    const store = createLinkPreviewsStore(vi.fn().mockResolvedValue(standard), write);
    await store.getState().setEnabled(false);
    expect(write).toHaveBeenCalledExactlyOnceWith(false);
    expect(store.getState().setting?.previews).toBe(false);
    expect(store.getState().error).toBeNull();
  });

  it("keeps a failed read's code and clears it on a retry", async () => {
    const read = vi.fn()
      .mockRejectedValueOnce({ code: "link_previews_unavailable" })
      .mockResolvedValueOnce(standard);
    const store = createLinkPreviewsStore(read);
    await store.getState().load();
    expect(store.getState().error).toBe("link_previews_unavailable");
    await store.getState().load();
    expect(store.getState().error).toBeNull();
    expect(store.getState().setting).toEqual(standard);
  });

  it("reports a refused write and keeps the host's last answer", async () => {
    const store = createLinkPreviewsStore(
      vi.fn().mockResolvedValue(standard),
      vi.fn().mockRejectedValue({ code: "link_previews_unavailable" }),
    );
    await store.getState().load();
    await expect(store.getState().setEnabled(false)).rejects.toEqual({ code: "link_previews_unavailable" });
    expect(store.getState().setting).toEqual(standard);
    expect(store.getState().error).toBe("link_previews_unavailable");
  });
});
