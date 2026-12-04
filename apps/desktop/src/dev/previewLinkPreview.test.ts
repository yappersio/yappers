import { invoke, type InvokeArgs } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildPreviewWorld,
  createDirectMessageBackend,
  createScopedBackend,
  previewIds,
  type PreviewHost,
  type PreviewScenarioName,
} from "../../e2e/preview/index.mjs";
import { getConversationPage } from "../bridge/backend";
import { openExternalUrl } from "../bridge/linkOpenerBridge";
import { scopedPreviewJoin } from "../bridge/linkPreviewBridge";
import { scopedChannelMessages } from "../bridge/scopedMessagesBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const LOCAL = previewIds.localAccountId;
const AIKO = previewIds.account("aiko");
const TOKYO = previewIds.space("tokyo");
const LAB = previewIds.channel("tokyo", "message-lab");

/** Puts the scenario's backends behind the mocked `invoke`; `runScheduled` lands the waits. */
function install(scenario: PreviewScenarioName = "message-body") {
  const scheduled: (() => void)[] = [];
  const host: PreviewHost = {
    emit: () => undefined,
    revision: () => 12,
    accountId: () => LOCAL,
    deviceId: () => previewIds.localDeviceId,
    schedule: (callback) => {
      scheduled.push(callback);
    },
  };
  const world = buildPreviewWorld(scenario);
  const direct = createDirectMessageBackend(world, host);
  const scoped = createScopedBackend(world, host);
  const route = (command: string, args?: InvokeArgs) =>
    direct.handles(command) ? direct.invoke(command, args) : scoped.invoke(command, args);
  vi.mocked(invoke).mockImplementation(route);
  return {
    route,
    runScheduled() {
      for (const callback of scheduled.splice(0)) callback();
    },
    opened: () => scoped.invoke("preview_opened_urls", {}) as Promise<string[]>,
  };
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

afterEach(() => {
  Reflect.deleteProperty(globalThis, "window");
  Reflect.deleteProperty(globalThis, "__TAURI_INTERNALS__");
});

describe("the preview's Space invitation answers (test round 1, T7)", () => {
  it("answers an invite link with the Space's details, as the bridge reads them", async () => {
    install();
    const preview = await scopedPreviewJoin(`yapinvite1:${"A".repeat(40)}`);
    expect(preview).toMatchObject({
      status: "open",
      linkKind: "invite",
      details: {
        spaceName: "Kamakura Day Trip",
        memberCount: 12,
        onlineCount: 4,
        inviterName: "Aiko Tanaka",
        historyPolicy: "all",
      },
    });
    expect(preview.details?.expiresAtMs).toBeGreaterThan(Date.now());
  });

  it("answers a from-grant Space with its history policy", async () => {
    install();
    const preview = await scopedPreviewJoin(`yapinvite1:${"FROMGRANT".repeat(5)}`);
    expect(preview.details?.historyPolicy).toBe("fromGrant");
  });

  it("answers a join link as one that needs approval, with no end", async () => {
    install();
    const preview = await scopedPreviewJoin(`yapjoin1:${"B".repeat(40)}`);
    expect(preview).toMatchObject({
      status: "open",
      linkKind: "join",
      details: { admission: "approval" },
    });
    expect(preview.details?.expiresAtMs).toBeNull();
  });

  it("reads the link out of a deep link", async () => {
    install();
    const link = `yapinvite1:${"C".repeat(40)}`;
    const preview = await scopedPreviewJoin(`yappers://spaces/join?link=${link}`);
    expect(preview.linkText).toBe(link);
    expect(preview.linkKind).toBe("invite");
  });

  it("picks a state from a marker in the link", async () => {
    install();
    const status = async (marker: string) =>
      (await scopedPreviewJoin(`yapinvite1:${marker}xxxx`)).status;
    expect(await status("MEMBER")).toBe("alreadyMember");
    expect(await status("EXPIRED")).toBe("expired");
    expect(await status("REVOKED")).toBe("revoked");
    expect(await status("NOTFORYOU")).toBe("notForYou");
    expect(await status("INVALID")).toBe("invalid");
    expect(await status("UNREACHABLE")).toBe("unreachable");
  });

  it("gives a member the details of the Space, and an expired link only its name", async () => {
    install();
    const member = await scopedPreviewJoin("yapjoin1:MEMBERxxxx");
    expect(member.details?.spaceName).toBe("Tokyo Crew");
    const expired = await scopedPreviewJoin("yapinvite1:EXPIREDxxxx");
    expect(expired.details).toBeNull();
    expect(expired.hintedName).toBe("Night Owls");
    const invalid = await scopedPreviewJoin("yapinvite1:INVALIDxxxx");
    expect(invalid).toEqual({
      status: "invalid",
      spaceId: null,
      linkKind: null,
      linkText: null,
      hintedName: null,
      details: null,
    });
  });

  it("holds a marked link back until the scheduled wait is over", async () => {
    const { runScheduled } = install();
    let landed = false;
    const pending = scopedPreviewJoin("yapinvite1:SLOWxxxx").then((preview) => {
      landed = true;
      return preview;
    });
    await Promise.resolve();
    expect(landed).toBe(false);
    runScheduled();
    await expect(pending).resolves.toMatchObject({ status: "open" });
  });

  it("refuses an empty link the way the backend does", async () => {
    install();
    await expect(scopedPreviewJoin("")).rejects.toMatchObject({ code: "scoped_invalid_input" });
  });
});

describe("the preview's browser (test round 1, T6)", () => {
  /** The opener plugin keeps its own copy of `invoke`: it is given the page's IPC as Tauri does. */
  function connectPlugin(route: (command: string, args?: InvokeArgs) => unknown): void {
    Object.assign(globalThis, {
      window: globalThis,
      __TAURI_INTERNALS__: { invoke: (command: string, args?: InvokeArgs) => route(command, args) },
    });
  }

  it("records what the opener was asked to open, and nothing leaves the page", async () => {
    const { opened, route } = install();
    connectPlugin(route);
    await openExternalUrl("https://example.com/a");
    await openExternalUrl("http://example.org/b");
    expect(await opened()).toEqual(["https://example.com/a", "http://example.org/b"]);
  });

  it("does not hand the opener an address that is no web address", async () => {
    const { opened, route } = install();
    connectPlugin(route);
    await expect(openExternalUrl("file:///etc/passwd")).rejects.toThrow("url is invalid");
    await expect(openExternalUrl("javascript:alert(1)")).rejects.toThrow("url is invalid");
    expect(await opened()).toEqual([]);
  });
});

describe("the preview's message lab (test round 1, wave 4)", () => {
  it("has the lab channel in the message-body world only", async () => {
    install("default");
    await expect(scopedChannelMessages(TOKYO, LAB, null, 100)).rejects.toBeDefined();
    install("message-body");
    const page = await scopedChannelMessages(TOKYO, LAB, null, 100);
    expect(page.messages.length).toBeGreaterThan(20);
  });

  it("holds replies in every state of a Space", async () => {
    install();
    const { messages } = await scopedChannelMessages(TOKYO, LAB, null, 100);
    const byText = (text: string) =>
      messages.find(
        (message) => message.content.kind === "available" && message.content.text === text,
      );
    const toMine = byText("Thanks! Seven works for everyone")?.replyTo;
    expect(toMine).toMatchObject({
      state: "available",
      excerpt: "Booked for 7, under Tanaka",
      mentionsReader: true,
    });
    const toDeleted = byText("A reply to a message that was deleted")?.replyTo;
    expect(toDeleted).toMatchObject({ state: "deleted", excerpt: null });
    const toMissing = byText("A reply to a message this device does not hold")?.replyTo;
    expect(toMissing).toMatchObject({ state: "missing", authorAccountId: null });
    const toPhoto = byText("Love this one")?.replyTo;
    expect(toPhoto).toMatchObject({ state: "available", hasAttachments: true, excerpt: "" });
  });

  it("holds replies in a conversation, in each state", async () => {
    install();
    const { messages } = await getConversationPage(AIKO, null);
    const byText = (text: string) => messages.find((message) => message.text === text);
    expect(byText("Yes, checking it now")?.replyTo).toMatchObject({
      state: "available",
      mentionsReader: false,
    });
    expect(byText("This is a reply to your first line")?.replyTo).toMatchObject({
      state: "available",
      mentionsReader: true,
    });
    expect(byText("A reply to something this device no longer has")?.replyTo).toMatchObject({
      state: "missing",
      authorAccountId: null,
    });
  });
});
