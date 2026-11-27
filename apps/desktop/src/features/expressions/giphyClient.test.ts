import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";

import { fetchGiphyPage } from "./giphyClient";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const ITEM = {
  id: "abc123",
  title: "A waving crab",
  animatedUrl: "https://media.giphy.com/media/abc123/giphy.gif",
  stillUrl: "https://media.giphy.com/media/abc123/giphy_s.gif",
  width: 480,
  height: 270,
};

const query = (overrides: Partial<Parameters<typeof fetchGiphyPage>[0]> = {}) => ({
  query: "",
  offset: 0,
  rating: "pg-13",
  locale: "en",
  ...overrides,
});

describe("the GIPHY client", () => {
  beforeEach(() => vi.mocked(invoke).mockReset());

  it("asks Rust for a page, never the webview for a key", async () => {
    const fetchSpy = vi.spyOn(globalThis, "fetch");
    vi.mocked(invoke).mockResolvedValue({
      state: "ready",
      items: [ITEM],
      nextOffset: 24,
    });
    const page = await fetchGiphyPage(query({ query: "cat", offset: 24 }), "search");
    expect(invoke).toHaveBeenLastCalledWith("gif_provider_page", {
      request: {
        provider: "giphy",
        mode: "search",
        query: "cat",
        offset: 24,
        rating: "pg-13",
        locale: "en",
      },
    });
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(page).toEqual({ state: "ready", items: [ITEM], nextOffset: 24 });
    fetchSpy.mockRestore();
  });

  it("keeps the search and trending modes distinct", async () => {
    vi.mocked(invoke).mockResolvedValue({ state: "empty" });
    await fetchGiphyPage(query(), "trending");
    expect(vi.mocked(invoke).mock.calls[0]?.[1]).toMatchObject({
      request: { mode: "trending", query: "" },
    });
  });

  it("carries the rate limit's retry time", async () => {
    vi.mocked(invoke).mockResolvedValue({ state: "rateLimited", retryAtMs: 31_000 });
    expect(await fetchGiphyPage(query(), "trending")).toEqual({
      state: "rateLimited",
      retryAtMs: 31_000,
    });
  });

  it("refuses a malformed page from the host", async () => {
    vi.mocked(invoke).mockResolvedValue({
      state: "ready",
      items: [{ ...ITEM, extra: true }],
      nextOffset: null,
    });
    await expect(fetchGiphyPage(query(), "trending")).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValue({ state: "ready", items: [ITEM], nextOffset: -1 });
    await expect(fetchGiphyPage(query(), "trending")).rejects.toThrow();
  });
});
