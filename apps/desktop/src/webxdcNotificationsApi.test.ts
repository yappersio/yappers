import { describe, expect, it } from "vitest";
import source from "../src-tauri/src/webxdc/webxdc.js?raw";

type Listed = { id: string; at: number; title: string; body: string };

type Notifications = {
  readonly permission: string;
  schedule(options: unknown): Promise<void>;
  cancel(id: unknown): Promise<boolean>;
  list(): Promise<Listed[]>;
};

type Page = {
  webxdc: { notifications?: Notifications };
  __webxdcNotificationsResult: (id: string, ok: boolean, value: unknown) => void;
};

type Posted = { type: string; id: string; nid?: string; at?: number; title?: string; body?: string };

/** The page as the host serves it, with `notifications` as the host's prelude names it. */
function load(notifications?: string): { page: Page; posted: Posted[] } {
  const posted: Posted[] = [];
  const window = {
    __WEBXDC_INITIAL__: {
      selfAddr: "a".repeat(64),
      selfName: "me",
      context: "dm",
      canWrite: true,
      local: {},
      storageQuotaBytes: 5 * 1024 * 1024,
      ...(notifications === undefined ? {} : { notifications }),
    },
    ipc: { postMessage: (text: string) => posted.push(JSON.parse(text) as Posted) },
  };
  new Function("window", source)(window);
  return { page: window as unknown as Page, posted };
}

const HOUR = 3_600_000;

async function refusal(promise: Promise<unknown>): Promise<{ name: string; code: string; message: string }> {
  try {
    await promise;
  } catch (error) {
    return error as { name: string; code: string; message: string };
  }
  throw new Error("resolved");
}

describe("webxdc.notifications", () => {
  it("exists only for a Yapp whose manifest asks for it", () => {
    expect(load().page.webxdc.notifications).toBeUndefined();
    const notifications = load("granted").page.webxdc.notifications!;
    expect(notifications.permission).toBe("granted");
    expect(Object.isFrozen(notifications)).toBe(true);
    expect(load("off").page.webxdc.notifications!.permission).toBe("off");
  });

  it("posts a schedule and settles it with the host's answer", async () => {
    const { page, posted } = load("granted");
    const at = Date.now() + HOUR;
    const done = page.webxdc.notifications!.schedule({ id: "rsvp", at, title: "Board games", body: "Sat 17:00" });
    expect(posted).toEqual([
      { type: "notify-schedule", id: posted[0]!.id, nid: "rsvp", at, title: "Board games", body: "Sat 17:00" },
    ]);
    page.__webxdcNotificationsResult(posted[0]!.id, true, null);
    await expect(done).resolves.toBeUndefined();
  });

  it("rejects with the host's code, so a page can tell the person why", async () => {
    const { page, posted } = load("denied");
    const done = page.webxdc.notifications!.schedule({ id: "r", at: Date.now() + HOUR, title: "t" });
    page.__webxdcNotificationsResult(posted[0]!.id, false, "not_granted");
    const error = await refusal(done);
    expect(error.name).toBe("NotificationsError");
    expect(error.code).toBe("not_granted");
    expect(error.message).toBe("webxdc.notifications refused: not_granted");
    // An unknown code from a newer host reads as unavailable.
    const next = page.webxdc.notifications!.list();
    page.__webxdcNotificationsResult(posted[1]!.id, false, "something_new");
    expect((await refusal(next)).code).toBe("unavailable");
  });

  it("refuses every bound before it posts anything", async () => {
    const { page, posted } = load("granted");
    const notifications = page.webxdc.notifications!;
    const now = Date.now();
    const code = async (options: unknown) => (await refusal(notifications.schedule(options))).code;
    expect(await code({ id: "r", at: now - 1, title: "t" })).toBe("in_the_past");
    expect(await code({ id: "r", at: now + 367 * 24 * HOUR, title: "t" })).toBe("too_far_ahead");
    expect(await code({ id: "r", at: now + HOUR + 0.5, title: "t" })).toBe("invalid_time");
    expect(await code({ id: "r", at: "tomorrow", title: "t" })).toBe("invalid_time");
    expect(await code({ id: "", at: now + HOUR, title: "t" })).toBe("invalid_id");
    expect(await code({ id: "x".repeat(65), at: now + HOUR, title: "t" })).toBe("invalid_id");
    expect(await code({ id: "r", at: now + HOUR, title: " " })).toBe("invalid_title");
    expect(await code({ id: "r", at: now + HOUR, title: "t".repeat(65) })).toBe("title_too_long");
    expect(await code({ id: "r", at: now + HOUR, title: "t", body: "b".repeat(201) })).toBe("body_too_long");
    // Characters, not UTF-16 units: 64 emoji fit the title.
    void notifications.schedule({ id: "r", at: now + HOUR, title: "🎲".repeat(64) });
    expect(posted).toHaveLength(1);
  });

  it("cancels and lists through the host", async () => {
    const { page, posted } = load("granted");
    const cancelled = page.webxdc.notifications!.cancel("rsvp");
    expect(posted[0]).toMatchObject({ type: "notify-cancel", nid: "rsvp" });
    page.__webxdcNotificationsResult(posted[0]!.id, true, true);
    await expect(cancelled).resolves.toBe(true);
    const listed = page.webxdc.notifications!.list();
    expect(posted[1]).toEqual({ type: "notify-list", id: posted[1]!.id });
    page.__webxdcNotificationsResult(posted[1]!.id, true, [{ id: "a", at: 5, title: "t", body: "" }]);
    const list = await listed;
    expect(list).toEqual([{ id: "a", at: 5, title: "t", body: "" }]);
    expect(Object.isFrozen(list[0])).toBe(true);
  });

  it("keeps at most sixteen calls waiting", async () => {
    const { page } = load("granted");
    for (let index = 0; index < 16; index += 1) void page.webxdc.notifications!.list();
    expect((await refusal(page.webxdc.notifications!.list())).code).toBe("rate_limited");
  });
});
