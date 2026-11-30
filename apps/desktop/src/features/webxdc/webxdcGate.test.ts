import { beforeEach, describe, expect, it } from "vitest";

import type { DmAttachmentSnapshot } from "../../bridge/backend";
import { memoryStorage } from "../../test/scopedStorage";
import { decideWebxdcGate, decideWebxdcQuota, webxdcPhraseMatches } from "./webxdcGate";
import {
  cancelWebxdcGate,
  requestWebxdcOpen,
  trustWebxdcApp,
  webxdcStore,
  type WebxdcOpenRequest,
} from "./webxdcStore";
import { createWebxdcTrust, parseWebxdcTrust } from "./webxdcTrust";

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

  it("loads the app only after the trust card is accepted", () => {
    webxdcStore.setState({ gate: { request, step: "trust", changed: false, official: false } });
    trustWebxdcApp();
    expect(webxdcStore.getState().gate).toBeNull();
    expect(webxdcStore.getState().runner?.instance.instance).toBe(request.instance.instance);
    expect(webxdcStore.getState().runner?.phase).toBe("opening");
  });
});
