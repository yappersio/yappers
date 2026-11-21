import { describe, expect, it, vi } from "vitest";

const listen = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/event", () => ({ listen }));

import {
  listenForRefusedNavigation,
  parseRefusedNavigation,
  REFUSED_NAVIGATION_EVENT,
} from "./refusedNavigationBridge";

describe("a navigation the host refused", () => {
  it("is offered only as a web address", () => {
    expect(parseRefusedNavigation("https://example.com/a?b=c")).toBe("https://example.com/a?b=c");
    expect(parseRefusedNavigation("http://example.com/")).toBe("http://example.com/");
    for (const payload of ["javascript:alert(1)", "file:///C:/x", "tauri://localhost/", "", 1, null, {}]) {
      expect(parseRefusedNavigation(payload)).toBeNull();
    }
    expect(parseRefusedNavigation(`https://example.com/${"a".repeat(5_000)}`)).toBeNull();
  });

  it("hands on a well-formed address and ignores the rest", async () => {
    let handler: ((event: { payload: unknown }) => void) | undefined;
    listen.mockImplementation((name: string, callback: typeof handler) => {
      expect(name).toBe(REFUSED_NAVIGATION_EVENT);
      handler = callback;
      return Promise.resolve(() => undefined);
    });
    const seen: string[] = [];
    await listenForRefusedNavigation((url) => seen.push(url));
    handler?.({ payload: "javascript:alert(1)" });
    handler?.({ payload: "https://example.com/" });
    expect(seen).toEqual(["https://example.com/"]);
  });
});
