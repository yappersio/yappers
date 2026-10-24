import { describe, expect, it, vi } from "vitest";

import type {
  AppSnapshot,
  ContactSnapshot,
} from "../../bridge/backend";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import {
  blockSnapshotMatchesTarget,
  conversationBlockRequest,
  projectConversationProfile,
} from "./messageControlsModel";

const contact: ContactSnapshot = {
  accountId: "peer",
  state: "accepted",
  requestId: null,
  canAccept: false,
  canIgnore: false,
  canBlock: true,
  profile: {
    displayName: "Ada",
    about: "About",
    status: "Ready",
    hasAvatar: true, photoHash: null, banner: null,
    revision: 2,
  },
};

describe("conversation controls", () => {
  it("projects only approved snapshot profile fields", () => {
    const projection = projectConversationProfile(contact);
    expect(projection).toEqual({
      accountId: "peer",
      displayName: "Ada",
      about: "About",
      status: "Ready",
      relationship: "accepted",
    });
    expect(projection).not.toHaveProperty("hasAvatar");
    expect(projection).not.toHaveProperty("revision");
  });

  it("accepts a block response only for the active account and peer", () => {
    const snapshot = readySnapshot({
      ...contact,
      state: "blocked",
      canBlock: false,
    });
    expect(blockSnapshotMatchesTarget(snapshot, "account", "peer")).toBe(true);
    expect(blockSnapshotMatchesTarget(snapshot, "other", "peer")).toBe(false);
    expect(blockSnapshotMatchesTarget(snapshot, "account", "other")).toBe(false);
  });
});

describe("conversationBlockRequest", () => {
  const blockedSnapshot = readySnapshot({ ...contact, state: "blocked", canBlock: false });

  function request(overrides: Partial<Parameters<typeof conversationBlockRequest>[0]> = {}) {
    return conversationBlockRequest({
      text: enCatalog.messages,
      name: "Ada",
      accountId: "account",
      peerAccountId: "peer",
      callLines: [],
      isCurrent: () => true,
      block: async () => blockedSnapshot,
      endCalls: async () => undefined,
      ...overrides,
    });
  }

  it("asks a danger question that names the person and what a block does", () => {
    const built = request();
    expect(built.title).toBe("Block Ada?");
    expect(built.description).toBe(enCatalog.messages.blockDetail);
    expect(built.confirmLabel).toBe("Block");
    expect(built.tone).toBe("danger");
    expect(built.target?.key).toBe("block:peer");
  });

  it("says the call and the stream that end with the block, in English and Turkish", () => {
    const lines = [
      "This also ends your call with Ada.",
      "This also stops the stream you are watching from Ada.",
    ];
    expect(request({ callLines: lines }).description).toBe(
      `${enCatalog.messages.blockDetail} ${lines.join(" ")}`,
    );
    const turkish = "Bu ayrıca Ada ile görüşmeni de bitirir.";
    const tr = request({ text: trCatalog.messages, callLines: [turkish] });
    expect(tr.description).toBe(`${trCatalog.messages.blockDetail} ${turkish}`);
  });

  it("blocks when confirmed, then ends the calls with the person, and hands the snapshot back", async () => {
    const order: string[] = [];
    const built = request({
      block: async () => {
        order.push("block");
        return blockedSnapshot;
      },
      endCalls: async () => {
        order.push("endCalls");
      },
    });
    await expect(built.action?.(new AbortController().signal)).resolves.toEqual({
      ok: true,
      value: blockedSnapshot,
    });
    expect(order).toEqual(["block", "endCalls"]);
  });

  it("ends no call when the block was refused or not confirmed by the snapshot", async () => {
    const endCalls = vi.fn(async () => undefined);
    const refused = request({
      block: async () => {
        throw { code: "friend_network_unavailable" };
      },
      endCalls,
    });
    await expect(refused.action?.(new AbortController().signal)).resolves.toMatchObject({ ok: false });
    const unconfirmed = request({
      block: async () => readySnapshot({ ...contact, state: "accepted" }),
      endCalls,
    });
    await expect(unconfirmed.action?.(new AbortController().signal)).resolves.toEqual({
      ok: false,
      message: enCatalog.messages.controlFailed("message_control_target_mismatch"),
    });
    expect(endCalls).not.toHaveBeenCalled();
  });

  it("closes on its own once the person cannot be blocked from here any more", () => {
    let blockable = true;
    const built = request({ isCurrent: () => blockable });
    blockable = false;
    expect(built.target?.isCurrent()).toBe(false);
  });
});

function readySnapshot(blocked: ContactSnapshot): AppSnapshot {
  return {
    revision: 2,
    backend: {
      storeOpen: true,
      schemaVersion: 1,
      supportedSchemaVersion: 1,
      contentStorageDegraded: false,
      network: { state: "ready" },
      mailbox: { state: "ready" },
    },
    account: {
      state: "ready",
      accountId: "account",
      deviceId: "device",
      deviceGeneration: 1,
      profile: null,
      friendInvite: null,
      contacts: [blocked],
      devices: { manifestId: "manifest", items: [] },
      isAdmin: false,
      backupPending: false,
    },
  };
}
