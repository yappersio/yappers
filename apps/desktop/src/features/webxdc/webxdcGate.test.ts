import { beforeEach, describe, expect, it, vi } from "vitest";

import type { DmAttachmentSnapshot } from "../../bridge/backend";
import { memoryStorage } from "../../test/scopedStorage";
import { decideWebxdcGate, decideWebxdcQuota, permissionsToAsk, webxdcPhraseMatches } from "./webxdcGate";
import {
  acceptWebxdcQuota,
  answerWebxdcPermissions,
  cancelWebxdcGate,
  requestWebxdcOpen,
  requestWebxdcOpenFromReminder,
  takePendingOpen,
  trustWebxdcApp,
  webxdcStore,
  type WebxdcOpenRequest,
} from "./webxdcStore";

const bridge = vi.hoisted(() => ({
  permissions: [] as string[],
  state: "prompt",
  answers: [] as Array<[string, string, boolean]>,
  /** Holds the host's permission and quota writes until it settles. */
  hold: null as Promise<void> | null,
  quotas: 0,
}));

vi.mock("../../bridge/webxdcBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/webxdcBridge")>()),
  webxdcManifest: async () => ({
    description: null, author: null, homepage: null, categories: [], l10n: {}, storageQuotaBytes: null, linkVideo: false,
    permissions: bridge.permissions,
  }),
  webxdcPermissions: async () => ({ notifications: bridge.state }),
  answerWebxdcPermission: async (hash: string, permission: string, allow: boolean) => {
    bridge.answers.push([hash, permission, allow]);
    await bridge.hold;
    bridge.state = allow ? "granted" : "denied";
    return { notifications: bridge.state };
  },
  answerYappStorageQuota: async () => { bridge.quotas += 1; await bridge.hold; },
}));
import { createWebxdcTrust, parseWebxdcTrust, webxdcTrust } from "./webxdcTrust";

const HASH = "a".repeat(64);
const OTHER_HASH = "b".repeat(64);
const NAME = "Checklist";

function facts(trust: ReturnType<typeof createWebxdcTrust>, hash = HASH, name = NAME) {
  return {
    introAccepted: trust.introAccepted(),
    trusted: trust.isTrusted(hash),
    changed: trust.changed(hash, name),
    official: false,
  };
}

function freshTrust() {
  const storage = memoryStorage();
  return createWebxdcTrust(() => storage);
}

const bundle: DmAttachmentSnapshot = {
  contentId: "c".repeat(64),
  fileName: "checklist.xdc",
  mediaType: "application/zip",
  plaintextBytes: 3_412,
  state: "available",
  failure: null,
  fetchCancelId: null,
};

const request: WebxdcOpenRequest = {
  instance: {
    instance: "d".repeat(32),
    peerAccountId: "e".repeat(64),
    createdBy: "f".repeat(64),
    context: "dm",
    manifestName: NAME,
    iconHash: null,
    bundleHash: HASH,
    deliveryId: "1".repeat(32),
    bundleContentId: "2".repeat(64),
    bundleFileName: "checklist.xdc",
    bundleBytes: 3_412,
    lastSerial: 0,
    lastSeenSerial: 0,
    summary: null,
    needsNewer: false,
  },
  chat: { kind: "dm", peerAccountId: "e".repeat(64), name: "Kenji" },
  selfName: "Deniz",
  senderName: "Kenji",
  bundle,
};

describe("the mini app gate", () => {
  it("asks for a storage raise only when the effective quota grows", () => {
    expect(decideWebxdcQuota(null, 0)).toBeNull();
    expect(decideWebxdcQuota(1_000, 0)).toEqual({ previousBytes: 0, nowBytes: 1_000 });
    expect(decideWebxdcQuota(1_000, 1_000)).toBeNull();
    expect(decideWebxdcQuota(64 * 1024 * 1024, 0, 5 * 1024 * 1024))
      .toEqual({ previousBytes: 0, nowBytes: 5 * 1024 * 1024 });
    expect(decideWebxdcQuota(4 * 1024 * 1024, 5 * 1024 * 1024, 5 * 1024 * 1024)).toBeNull();
  });

  it("shows the introduction on the first open only, then the trust card, then opens", () => {
    const trust = freshTrust();
    expect(decideWebxdcGate(facts(trust))).toEqual({ kind: "intro" });
    trust.acceptIntro();
    expect(decideWebxdcGate(facts(trust))).toEqual({ kind: "trust", changed: false, official: false });
    trust.trust(HASH, NAME);
    expect(decideWebxdcGate(facts(trust))).toEqual({ kind: "open" });
    // A later app still meets the trust card, never the introduction again.
    expect(decideWebxdcGate(facts(trust, OTHER_HASH, "Tic-tac-toe"))).toEqual({
      kind: "trust",
      changed: false,
      official: false,
    });
  });

  it("keeps the continue button disabled until the catalog's word matches, trimmed and without case", () => {
    expect(webxdcPhraseMatches("", "I understand", "en")).toBe(false);
    expect(webxdcPhraseMatches("I understan", "I understand", "en")).toBe(false);
    expect(webxdcPhraseMatches("  i UNDERSTAND  ", "I understand", "en")).toBe(true);
    expect(webxdcPhraseMatches("anladim", "anladım", "tr")).toBe(false);
    expect(webxdcPhraseMatches(" ANLADIM ", "anladım", "tr")).toBe(true);
  });

  it("asks again for a changed hash under the same name, and says it changed", () => {
    const trust = freshTrust();
    trust.acceptIntro();
    trust.trust(HASH, NAME);
    expect(decideWebxdcGate(facts(trust, OTHER_HASH, "  checklist "))).toEqual({
      kind: "trust",
      changed: true,
      official: false,
    });
    expect(decideWebxdcGate(facts(trust, OTHER_HASH, "Tic-tac-toe"))).toEqual({
      kind: "trust",
      changed: false,
      official: false,
    });
  });

  it("keeps trust unanswered when the storage card is cancelled", () => {
    webxdcStore.setState({
      gate: { request, step: "trust", changed: false, official: false },
    });
    // `requestWebxdcOpen` would use the singleton store; this test drives the
    // same transition through the exposed trust action.
    trustWebxdcApp(1_048_576);
    expect(webxdcStore.getState().gate?.step).toBe("storage");
    cancelWebxdcGate();
    expect(webxdcStore.getState().gate).toBeNull();
  });

  it("opens without asking when the same app hash arrives from another delivery or chat", () => {
    const trust = freshTrust();
    trust.acceptIntro();
    trust.trust(HASH, NAME);
    const channelRequest: WebxdcOpenRequest = {
      instance: {
        instance: "9".repeat(32),
        roomId: "8".repeat(64),
        channelId: "7".repeat(64),
        operationId: "6".repeat(64),
        createdBy: "5".repeat(64),
        context: "group",
        manifestName: NAME,
        iconHash: null,
        bundleHash: HASH,
        bundleOriginId: "4".repeat(64),
        bundleFileName: "checklist.xdc",
        bundleBytes: 3_412,
        lastSerial: 0,
        lastSeenSerial: 0,
        summary: null,
        needsNewer: false,
      },
      chat: { kind: "channel", roomId: "8".repeat(64), channelId: "7".repeat(64), name: "general" },
      selfName: "Deniz",
      senderName: "Aiko",
      bundle: {
        originOperationId: "4".repeat(64),
        fileName: "checklist.xdc",
        mediaType: "application/zip",
        ciphertextBytes: 3_500,
        plaintextBytes: 3_412,
        state: "available",
      },
    };
    expect(decideWebxdcGate({
      introAccepted: trust.introAccepted(),
      trusted: trust.isTrusted(channelRequest.instance.bundleHash),
      changed: trust.changed(channelRequest.instance.bundleHash, NAME),
      official: false,
    })).toEqual({ kind: "open" });
  });

  it("marks an app from the signed catalog", () => {
    expect(decideWebxdcGate({
      introAccepted: true,
      trusted: false,
      changed: false,
      official: true,
    })).toEqual({ kind: "trust", changed: false, official: true });
  });

  it("reads this version's trust note and treats any other shape as nothing stored", () => {
    expect(parseWebxdcTrust(JSON.stringify({ version: 1, intro: true, apps: { [HASH]: { name: NAME } } })))
      .toEqual({ version: 1, intro: true, apps: { [HASH]: { name: NAME } }, quotas: {} });
    expect(parseWebxdcTrust(null)).toEqual({ version: 1, intro: false, apps: {}, quotas: {} });
    expect(parseWebxdcTrust("not json")).toEqual({ version: 1, intro: false, apps: {}, quotas: {} });
    expect(parseWebxdcTrust(JSON.stringify({ version: 2, intro: true, apps: {} })))
      .toEqual({ version: 1, intro: false, apps: {}, quotas: {} });
    expect(parseWebxdcTrust(JSON.stringify({ version: 1, intro: true, apps: { [HASH]: { name: 1 } } })))
      .toEqual({ version: 1, intro: false, apps: {}, quotas: {} });
    const trust = freshTrust();
    expect(trust.quota(HASH)).toBe(0);
    trust.grantQuota(HASH, 1_048_576);
    expect(trust.quota(HASH)).toBe(1_048_576);
  });
});

describe("the gate on the open path", () => {
  beforeEach(() => {
    webxdcStore.setState({ runner: null, gate: null });
  });

  it("opens nothing when either question is cancelled", () => {
    requestWebxdcOpen(request);
    expect(webxdcStore.getState().gate).toMatchObject({ step: "intro", request });
    expect(webxdcStore.getState().runner).toBeNull();
    cancelWebxdcGate();
    expect(webxdcStore.getState().gate).toBeNull();
    expect(webxdcStore.getState().runner).toBeNull();

    webxdcStore.setState({ gate: { request, step: "trust", changed: false, official: false } });
    cancelWebxdcGate();
    expect(webxdcStore.getState().gate).toBeNull();
    expect(webxdcStore.getState().runner).toBeNull();
  });

  it("loads the app only after the trust card is accepted", async () => {
    bridge.permissions = [];
    webxdcStore.setState({ gate: { request, step: "trust", changed: false, official: false } });
    trustWebxdcApp();
    expect(webxdcStore.getState().gate).toBeNull();
    await vi.waitFor(() => expect(webxdcStore.getState().runner?.instance.instance).toBe(request.instance.instance));
    expect(webxdcStore.getState().runner?.phase).toBe("opening");
  });
});

describe("the permission step", () => {
  beforeEach(() => {
    webxdcStore.setState({ runner: null, gate: null, pendingOpen: null });
    bridge.permissions = ["notifications"];
    bridge.state = "prompt";
    bridge.answers = [];
  });

  it("asks only about declared permissions never answered, and never while the switch is off", () => {
    expect(permissionsToAsk(["notifications"], { notifications: "prompt" })).toEqual(["notifications"]);
    expect(permissionsToAsk(["notifications"], { notifications: "granted" })).toEqual([]);
    expect(permissionsToAsk(["notifications"], { notifications: "denied" })).toEqual([]);
    expect(permissionsToAsk(["notifications"], { notifications: "off" })).toEqual([]);
    expect(permissionsToAsk([], { notifications: "prompt" })).toEqual([]);
  });

  it("asks after the trust card, remembers the answer and opens", async () => {
    webxdcStore.setState({ gate: { request, step: "trust", changed: false, official: false } });
    trustWebxdcApp();
    await vi.waitFor(() => expect(webxdcStore.getState().gate?.step).toBe("permission"));
    expect(webxdcStore.getState().gate?.permissions).toEqual(["notifications"]);
    expect(webxdcStore.getState().runner).toBeNull();
    await answerWebxdcPermissions(true);
    expect(bridge.answers).toEqual([[HASH, "notifications", true]]);
    expect(webxdcStore.getState().runner?.instance.instance).toBe(request.instance.instance);
    // Answered once: the next open of the same Yapp goes straight in.
    webxdcStore.setState({ runner: null, gate: { request, step: "trust", changed: false, official: false } });
    trustWebxdcApp();
    await vi.waitFor(() => expect(webxdcStore.getState().runner).not.toBeNull());
    expect(bridge.answers).toHaveLength(1);
  });

  it("a later version that adds a permission asks on its next open, like a quota raise", async () => {
    // Version 1 asks for nothing: it opens straight away and nothing is answered.
    bridge.permissions = [];
    webxdcStore.setState({ gate: { request, step: "trust", changed: false, official: false } });
    trustWebxdcApp();
    await vi.waitFor(() => expect(webxdcStore.getState().runner).not.toBeNull());
    expect(bridge.answers).toEqual([]);
    // Version 2 (the same lineage, so the same answers) declares notifications: asked once.
    bridge.permissions = ["notifications"];
    webxdcStore.setState({ runner: null, gate: { request, step: "trust", changed: true, official: false } });
    trustWebxdcApp();
    await vi.waitFor(() => expect(webxdcStore.getState().gate?.step).toBe("permission"));
    await answerWebxdcPermissions(true);
    expect(bridge.answers).toEqual([[HASH, "notifications", true]]);
  });

  it("a no is remembered too and still opens the Yapp", async () => {
    webxdcStore.setState({ gate: { request, step: "trust", changed: false, official: false } });
    trustWebxdcApp();
    await vi.waitFor(() => expect(webxdcStore.getState().gate?.step).toBe("permission"));
    await answerWebxdcPermissions(false);
    expect(bridge.answers).toEqual([[HASH, "notifications", false]]);
    expect(webxdcStore.getState().runner).not.toBeNull();
  });

  it("skips the question while the Settings switch is off", async () => {
    bridge.state = "off";
    webxdcStore.setState({ gate: { request, step: "trust", changed: false, official: false } });
    trustWebxdcApp();
    await vi.waitFor(() => expect(webxdcStore.getState().runner).not.toBeNull());
    expect(bridge.answers).toEqual([]);
  });

  it("cancel leaves nothing open and nothing answered", async () => {
    webxdcStore.setState({ gate: { request, step: "trust", changed: false, official: false } });
    trustWebxdcApp();
    await vi.waitFor(() => expect(webxdcStore.getState().gate?.step).toBe("permission"));
    cancelWebxdcGate();
    expect(webxdcStore.getState().runner).toBeNull();
    expect(bridge.answers).toEqual([]);
  });

  it("a tapped reminder's open is taken once, while fresh", () => {
    requestWebxdcOpenFromReminder("d".repeat(32), 1_000);
    expect(takePendingOpen("e".repeat(32), 1_000)).toBe(false);
    expect(takePendingOpen("d".repeat(32), 2_000)).toBe(true);
    expect(takePendingOpen("d".repeat(32), 2_000)).toBe(false);
    requestWebxdcOpenFromReminder("d".repeat(32), 1_000);
    expect(takePendingOpen("d".repeat(32), 1_000 + 61_000)).toBe(false);
  });
});

describe("one open at a time", () => {
  const other: WebxdcOpenRequest = { ...request, instance: { ...request.instance, instance: "9".repeat(32), bundleHash: OTHER_HASH } } as WebxdcOpenRequest;
  const running = () => webxdcStore.getState().runner?.instance.instance ?? null;
  const settled = async () => { for (let turn = 0; turn < 20; turn += 1) await Promise.resolve(); };
  let release: () => void;

  beforeEach(() => {
    cancelWebxdcGate();
    webxdcStore.setState({ runner: null, gate: null });
    bridge.permissions = [];
    bridge.state = "granted";
    bridge.answers = [];
    bridge.quotas = 0;
    bridge.hold = new Promise((resolve) => { release = resolve; });
  });

  const gates = {
    permission: () => {
      webxdcStore.setState({ gate: { request, step: "permission", changed: false, official: false, permissions: ["notifications"] } });
      return answerWebxdcPermissions(true);
    },
    quota: () => {
      webxdcStore.setState({ gate: { request, step: "storage", changed: false, official: false, quota: { previousBytes: 0, nowBytes: 1_000 } } });
      return acceptWebxdcQuota();
    },
  };

  it.each(["permission", "quota"] as const)("a late %s answer leaves a newer app open", async (step) => {
    const answering = gates[step]();
    webxdcStore.setState({ gate: { request: other, step: "trust", changed: false, official: false } });
    trustWebxdcApp();
    await settled();
    expect(running()).toBe(other.instance.instance);
    release();
    await answering;
    await settled();
    expect(running()).toBe(other.instance.instance);
  });

  it.each(["permission", "quota"] as const)("a late %s answer leaves a newer question standing", async (step) => {
    const answering = gates[step]();
    const unknown = { ...other, instance: { ...other.instance, bundleHash: "7".repeat(64) } } as WebxdcOpenRequest;
    requestWebxdcOpen(unknown);
    expect(webxdcStore.getState().gate?.request).toBe(unknown);
    release();
    await answering;
    await settled();
    expect(webxdcStore.getState().gate?.request).toBe(unknown);
    expect(running()).toBeNull();
  });

  it.each(["permission", "quota"] as const)("a %s answer opens nothing after a cancel, and is given once", async (step) => {
    const answering = gates[step]();
    await (step === "quota" ? acceptWebxdcQuota() : answerWebxdcPermissions(true));
    expect(step === "quota" ? bridge.quotas : bridge.answers.length).toBe(1);
    cancelWebxdcGate();
    release();
    await answering;
    await settled();
    expect(running()).toBeNull();
    expect(webxdcStore.getState().gate).toBeNull();
  });

  it("a newer choice takes an older question's place", async () => {
    vi.spyOn(webxdcTrust, "introAccepted").mockReturnValue(true);
    vi.spyOn(webxdcTrust, "isTrusted").mockImplementation((hash) => hash === OTHER_HASH);
    webxdcStore.setState({ gate: { request, step: "trust", changed: false, official: false } });
    requestWebxdcOpen(other);
    await settled();
    expect(webxdcStore.getState().gate).toBeNull();
    expect(running()).toBe(other.instance.instance);
    vi.restoreAllMocks();
  });
});
