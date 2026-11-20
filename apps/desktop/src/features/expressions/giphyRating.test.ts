import { describe, expect, it, vi } from "vitest";

import { fetchGiphyPage } from "./giphyClient";
import { pickerGiphyRating } from "./giphyRating";

const ok = () => new Response(JSON.stringify({ meta: { status: 200 }, data: [] }), { status: 200 });

// Review H4: the picker sends the Space's own rating on every GIPHY request.
describe("the picker's GIPHY rating", () => {
  it("sends the Space's rating in the request URL", async () => {
    const read = vi.fn(async () => "g" as const);
    const rating = await pickerGiphyRating("a".repeat(64), read);
    expect(read).toHaveBeenCalledWith("a".repeat(64));
    const fetchImpl = vi.fn<typeof fetch>(async () => ok());
    await fetchGiphyPage(
      { query: "", offset: 0, rating, locale: "en", signal: new AbortController().signal },
      fetchImpl,
      "fake-key",
    );
    const [url] = fetchImpl.mock.calls[0] ?? [];
    expect(new URL(String(url)).searchParams.get("rating")).toBe("g");
  });

  it("uses PG-13 in a DM and never asks a Space", async () => {
    const read = vi.fn(async () => "g" as const);
    expect(await pickerGiphyRating(undefined, read)).toBe("pg-13");
    expect(read).not.toHaveBeenCalled();
  });

  it("fails closed to G when the Space's rating cannot be read", async () => {
    const read = vi.fn(async (): Promise<"g" | "pg" | "pg-13"> => {
      throw new Error("offline");
    });
    expect(await pickerGiphyRating("b".repeat(64), read)).toBe("g");
  });
});
