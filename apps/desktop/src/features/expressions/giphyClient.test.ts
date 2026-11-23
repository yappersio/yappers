import { describe, expect, it, vi } from "vitest";

import { fetchGiphyPage } from "./giphyClient";

const ITEM = {
  id: "abc123",
  title: "A waving crab",
  images: {
    fixed_height: {
      url: "https://media.giphy.com/media/abc123/giphy.gif?cid=tracking",
      width: "480",
      height: "270",
    },
    fixed_height_still: {
      url: "https://media.giphy.com/media/abc123/giphy_s.gif",
    },
  },
};

const signal = () => new AbortController().signal;

describe("the GIPHY client", () => {
  it("makes no request without a key", async () => {
    const fetchImpl = vi.fn<typeof fetch>();
    const page = await fetchGiphyPage(
      { query: "", offset: 0, rating: "pg-13", locale: "en", signal: signal() },
      fetchImpl,
      "",
    );
    expect(page).toEqual({ state: "unavailable" });
    expect(fetchImpl).not.toHaveBeenCalled();
  });

  it("requests trending with the fixed page size, rating and language", async () => {
    const fetchImpl = vi.fn<typeof fetch>(async () => new Response(JSON.stringify({
      meta: { status: 200 },
      data: [ITEM],
    }), { status: 200 }));
    const page = await fetchGiphyPage(
      { query: "", offset: 0, rating: "pg", locale: "tr", signal: signal() },
      fetchImpl,
      "fake-key",
    );
    const [url, init] = fetchImpl.mock.calls[0] ?? [];
    const parsed = new URL(String(url));
    expect(parsed.origin + parsed.pathname).toBe("https://api.giphy.com/v1/gifs/trending");
    expect(parsed.searchParams.get("limit")).toBe("24");
    expect(parsed.searchParams.get("rating")).toBe("pg");
    expect(parsed.searchParams.get("lang")).toBe("tr");
    expect(init?.credentials).toBe("omit");
    expect(init?.cache).toBe("no-store");
    expect(init?.referrerPolicy).toBe("no-referrer");
    expect(page.state).toBe("ready");
    if (page.state !== "ready") return;
    expect(page.items[0]?.id).toBe("abc123");
    expect(page.items[0]?.animatedUrl).toBe(
      "https://media.giphy.com/media/abc123/giphy.gif",
    );
    expect(page.items[0]?.animatedUrl).not.toContain("fake-key");
  });

  it("searches only from two characters and omits an unknown language", async () => {
    const fetchImpl = vi.fn<typeof fetch>(async () => new Response(JSON.stringify({
      meta: { status: 200 },
      data: [ITEM],
    }), { status: 200 }));
    await fetchGiphyPage(
      { query: "a", offset: 0, rating: "pg-13", locale: "en", signal: signal() },
      fetchImpl,
      "fake-key",
    );
    expect(String(fetchImpl.mock.calls[0]?.[0])).toContain("/trending");
    await fetchGiphyPage(
      { query: "cat", offset: 24, rating: "pg-13", locale: "de", signal: signal() },
      fetchImpl,
      "fake-key",
    );
    const parsed = new URL(String(fetchImpl.mock.calls[1]?.[0]));
    expect(parsed.pathname).toBe("/v1/gifs/search");
    expect(parsed.searchParams.get("q")).toBe("cat");
    expect(parsed.searchParams.get("offset")).toBe("24");
    expect(parsed.searchParams.get("lang")).toBe("de");
    await fetchGiphyPage(
      { query: "cat", offset: 0, rating: "pg-13", locale: "pt-BR", signal: signal() },
      fetchImpl,
      "fake-key",
    );
    const portuguese = new URL(String(fetchImpl.mock.calls[2]?.[0]));
    expect(portuguese.searchParams.get("lang")).toBe("pt");
    await fetchGiphyPage(
      { query: "cat", offset: 0, rating: "pg-13", locale: "ja", signal: signal() },
      fetchImpl,
      "fake-key",
    );
    const unsupported = new URL(String(fetchImpl.mock.calls[3]?.[0]));
    expect(unsupported.searchParams.get("lang")).toBeNull();
  });

  it("keeps valid items beside a malformed one and errors when all are malformed", async () => {
    const response = (data: unknown[]) => vi.fn<typeof fetch>(async () =>
      new Response(JSON.stringify({ meta: { status: 200 }, data }), { status: 200 }));
    const mixed = await fetchGiphyPage(
      { query: "", offset: 0, rating: "pg-13", locale: "en", signal: signal() },
      response([ITEM, { id: "bad id" }]),
      "fake-key",
    );
    expect(mixed.state).toBe("ready");
    const allBad = await fetchGiphyPage(
      { query: "", offset: 0, rating: "pg-13", locale: "en", signal: signal() },
      response([{ id: "bad id" }, { id: "x" }]),
      "fake-key",
    );
    expect(allBad.state).toBe("unavailable");
  });

  it("maps 429 with Retry-After, 403, network and malformed JSON", async () => {
    const at = vi.spyOn(Date, "now").mockReturnValue(1_000);
    const rateLimited = await fetchGiphyPage(
      { query: "", offset: 0, rating: "pg-13", locale: "en", signal: signal() },
      vi.fn<typeof fetch>(async () => new Response("", {
        status: 429,
        headers: { "Retry-After": "30" },
      })),
      "fake-key",
    );
    expect(rateLimited).toEqual({ state: "rateLimited", retryAtMs: 31_000 });
    at.mockRestore();
    expect((await fetchGiphyPage(
      { query: "", offset: 0, rating: "pg-13", locale: "en", signal: signal() },
      vi.fn<typeof fetch>(async () => new Response("", { status: 403 })),
      "fake-key",
    )).state).toBe("unavailable");
    expect((await fetchGiphyPage(
      { query: "", offset: 0, rating: "pg-13", locale: "en", signal: signal() },
      vi.fn<typeof fetch>(async () => { throw new TypeError("offline"); }),
      "fake-key",
    )).state).toBe("offline");
    expect((await fetchGiphyPage(
      { query: "", offset: 0, rating: "pg-13", locale: "en", signal: signal() },
      vi.fn<typeof fetch>(async () => new Response("not json", { status: 200 })),
      "fake-key",
    )).state).toBe("unavailable");
  });

  it("never puts the key in a returned error", async () => {
    const page = await fetchGiphyPage(
      { query: "", offset: 0, rating: "pg-13", locale: "en", signal: signal() },
      vi.fn<typeof fetch>(async () => { throw new TypeError("offline"); }),
      "secret-key",
    );
    expect(JSON.stringify(page)).not.toContain("secret-key");
  });
});
