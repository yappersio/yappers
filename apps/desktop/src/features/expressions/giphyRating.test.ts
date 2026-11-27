import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";

import { fetchGiphyPage } from "./giphyClient";
import { pickerGiphyRating } from "./giphyRating";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

describe("the picker's GIPHY rating", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue({ state: "empty" });
  });

  it("sends the Space's rating in the page request", async () => {
    const read = vi.fn(async () => "g" as const);
    const rating = await pickerGiphyRating("a".repeat(64), read);
    expect(read).toHaveBeenCalledWith("a".repeat(64));
    await fetchGiphyPage(
      { query: "", offset: 0, rating, locale: "en" },
      "trending",
    );
    expect(vi.mocked(invoke).mock.calls[0]?.[1]).toMatchObject({
      request: { rating: "g" },
    });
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
