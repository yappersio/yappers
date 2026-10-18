import { describe, expect, it, vi } from "vitest";

import type { ServerLink } from "../../bridge/serverLinkBridge";
import {
  applyServerLinkText,
  normalizeServerLinkText,
  IDLE_SERVER_LINK_TEST,
  readServerLinkText,
  serverLinkError,
  serverLinkHosts,
  serverLinkTestFor,
  testServerLinkText,
  type ServerLinkTester,
} from "./serverLinkModel";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const LINK: ServerLink = {
  relays: ["https://a.example.org/", "https://b.example.org/"],
  mailbox: {
    endpoint_id: "c".repeat(64),
    direct_addresses: ["203.0.113.7:7843"],
    relay_urls: ["https://a.example.org/"],
  },
  pkarr: null,
};

function tester(overrides: Partial<ServerLinkTester> = {}): ServerLinkTester {
  return {
    read: vi.fn(async () => LINK),
    relay: vi.fn(async () => ({ ok: true as const, connectMs: 284, error: null })),
    mailbox: vi.fn(async () => ({ ok: true as const, connectMs: 312, error: null })),
    ...overrides,
  };
}

describe("testServerLinkText", () => {
  it("reads the trimmed link and tests every relay and the mailbox", async () => {
    const deps = tester({
      relay: vi.fn(async (url: string) =>
        url.startsWith("https://a.")
          ? { ok: true as const, connectMs: 284, error: null }
          : Promise.reject(new Error("gone")),
      ),
    });
    const result = await testServerLinkText("  yappers-server:abc \n", deps);
    expect(deps.read).toHaveBeenCalledWith("yappers-server:abc");
    expect(deps.mailbox).toHaveBeenCalledWith(LINK.mailbox);
    expect(result).toEqual({
      kind: "tested",
      text: "  yappers-server:abc \n",
      relays: [
        { url: LINK.relays[0], result: { ok: true, connectMs: 284, error: null } },
        { url: LINK.relays[1], result: { ok: false, connectMs: null, error: "unavailable", code: "backend_unavailable" } },
      ],
      mailbox: { ok: true, connectMs: 312, error: null },
    });
  });

  it("tests nothing for an empty or refused link", async () => {
    const deps = tester({
      read: vi.fn(async () => Promise.reject({ code: "server_link_version" })),
    });
    expect(await testServerLinkText(" ", deps)).toEqual({
      kind: "refused",
      text: " ",
      error: "empty",
    });
    expect(await testServerLinkText("x", deps)).toEqual({
      kind: "refused",
      text: "x",
      error: "version",
    });
    expect(deps.relay).not.toHaveBeenCalled();
    const lost = tester({ read: vi.fn(async () => Promise.reject(new Error("no backend"))) });
    expect(await testServerLinkText("x", lost)).toMatchObject({ error: "backend_unavailable" });
  });

  it("shows a result only beside the text it ran on", () => {
    const test = { kind: "testing" as const, text: "a" };
    expect(serverLinkTestFor(test, "a")).toBe(test);
    expect(serverLinkTestFor(test, "b")).toBe(IDLE_SERVER_LINK_TEST);
  });

  it("preserves future command codes in both link and connection-test failures", async () => {
    const deps = tester({ read: async () => { throw { code: "future_link_error" }; } });
    expect(await testServerLinkText("x", deps)).toMatchObject({ error: "future_link_error" });
    expect(await readServerLinkText("x", deps.read)).toEqual({ ok: false, error: "future_link_error" });
    const connection = await testServerLinkText("x", tester({
      relay: async () => { throw { code: "future_relay_error" }; },
      mailbox: async () => { throw { code: "future_mailbox_error" }; },
    }));
    if (connection.kind !== "tested") throw new Error("Expected connection results");
    expect(connection.relays[0]?.result).toMatchObject({ code: "future_relay_error" });
    expect(connection.mailbox).toMatchObject({ code: "future_mailbox_error" });
  });
});

describe("applyServerLinkText", () => {
  it("tells a refused link from another refusal", async () => {
    expect(await applyServerLinkText("", vi.fn())).toEqual({ kind: "invalid", error: "empty" });
    const malformed = vi.fn(async () => Promise.reject({ code: "server_link_malformed" }));
    expect(await applyServerLinkText("x", malformed)).toEqual({
      kind: "invalid",
      error: "malformed",
    });
    const silent = vi.fn(async () => Promise.reject({ code: "mailbox_unreachable" }));
    expect(await applyServerLinkText(" x ", silent)).toEqual({
      kind: "refused",
      code: "mailbox_unreachable",
    });
    expect(silent).toHaveBeenCalledWith("yappers-server:x");
    expect(serverLinkError("relay_settings_unavailable")).toBeNull();
  });

  it("names a link that does not read before anything is applied", async () => {
    const read = vi.fn(async () => LINK);
    expect(await readServerLinkText(" x ", read)).toEqual({ ok: true, link: LINK });
    expect(read).toHaveBeenCalledWith("yappers-server:x");
    expect(await readServerLinkText("", read)).toEqual({ ok: false, error: "empty" });
    const refused = vi.fn(async () => Promise.reject({ code: "server_link_relays" }));
    expect(await readServerLinkText("x", refused)).toEqual({ ok: false, error: "relays" });
  });

  it("names the relay that did not answer by its place in the link", async () => {
    const silent = vi.fn(async () =>
      Promise.reject({ code: "server_link_relay_unreachable", entry: 1 }),
    );
    expect(await applyServerLinkText("x", silent)).toEqual({ kind: "relay_unreachable", entry: 1 });
  });
});

describe("serverLinkHosts", () => {
  it("names the relays, then the hosts the mailbox is reached through", () => {
    expect(serverLinkHosts(LINK)).toEqual({
      relays: ["a.example.org", "b.example.org"],
      mailbox: ["a.example.org"],
    });
    const direct = {
      ...LINK,
      mailbox: { ...LINK.mailbox, relay_urls: [], direct_addresses: ["[2001:db8::7]:7843"] },
    };
    expect(serverLinkHosts(direct).mailbox).toEqual(["[2001:db8::7]"]);
  });
});

describe("normalizeServerLinkText", () => {
  it("drops the whitespace a terminal wraps into the link and gives a bare link its prefix", () => {
    expect(normalizeServerLinkText("  yappers-server:abc \n")).toBe("yappers-server:abc");
    expect(normalizeServerLinkText("ab\n  cd")).toBe("yappers-server:abcd");
    expect(normalizeServerLinkText("Yappers-Server:abc")).toBe("yappers-server:abc");
    expect(normalizeServerLinkText(" \n ")).toBe("");
  });
});
