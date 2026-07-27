import { describe, expect, it } from "vitest";

import type {
  AppSnapshot,
  ContactSnapshot,
} from "../../bridge/backend";
import {
  blockSnapshotMatchesTarget,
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
    hasAvatar: true,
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

function readySnapshot(blocked: ContactSnapshot): AppSnapshot {
  return {
    revision: 2,
    backend: {
      storeOpen: true,
      schemaVersion: 1,
      supportedSchemaVersion: 1,
      prereleaseDataArchived: false,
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
