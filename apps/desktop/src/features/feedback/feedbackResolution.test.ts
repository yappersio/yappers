import { describe, expect, it } from "vitest";

import type { AppSnapshot } from "../../bridge/backend";
import type { FeedbackNotice } from "./feedbackModel";
import { canonicalFeedbackResolved } from "./feedbackResolution";

function snapshot({
  revision = 8,
  accountId = "account-a",
  profileRevision = 3,
  deviceStatus = "revoked",
  deviceGeneration = 4,
  includeDevice = true,
}: {
  revision?: number;
  accountId?: string;
  profileRevision?: number | null;
  deviceStatus?: "active" | "inactive" | "revoked" | "conflict";
  deviceGeneration?: number;
  includeDevice?: boolean;
} = {}): AppSnapshot {
  return {
    revision,
    backend: {
      storeOpen: true,
      schemaVersion: 20,
      supportedSchemaVersion: 20,
      contentStorageDegraded: false,
      network: { state: "ready" },
      },
    account: {
      state: "ready",
      accountId,
      deviceId: "local-device",
      deviceGeneration: 1,
      isAdmin: true,
      backupPending: false,
      profile:
        profileRevision === null
          ? null
          : {
              displayName: "Ada",
              about: "",
              status: "",
              hasAvatar: false, photoHash: null, banner: null, automated: false,
              revision: profileRevision,
            },
      friendInvite: null,
      contacts: [],
      devices: {
        manifestId: "manifest-a",
        items: includeDevice
          ? [
              {
                deviceId: "device-a",
                deviceGeneration,
                status: deviceStatus,
                isLocal: false,
                irohEndpointId: null,
                name: null, platform: null, addedAtMs: null, lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false,
              },
            ]
          : [],
      },
    },
  };
}

function profileNotice(): FeedbackNotice {
  return {
    owner: {
      accountId: "account-a",
      surface: "profile",
      targetId: "account-a",
      generation: 2,
    },
    placement: "entity",
    tone: "degraded",
    message: "profile-refresh-pending",
    code: "profile_refresh_pending",
    retry: {
      kind: "refresh-snapshot",
      target: { accountId: "account-a", generation: 7 },
    },
    policy: {
      durability: "persistent",
      dismissal: "explicit-or-canonical-resolution",
    },
  };
}

function deviceNotice(): FeedbackNotice {
  return {
    owner: {
      accountId: "account-a",
      surface: "device",
      targetId: "device-a",
      generation: 4,
    },
    placement: "entity",
    tone: "degraded",
    message: "device-revoke-committed-degraded",
    code: "device_revoke_refresh_degraded",
    retry: {
      kind: "refresh-snapshot",
      target: { accountId: "account-a", generation: 8 },
    },
    policy: {
      durability: "persistent",
      dismissal: "explicit-or-canonical-resolution",
    },
  };
}

describe("canonical feedback resolution", () => {
  it("requires a newer profile revision on the ready owner account", () => {
    const notice = profileNotice();
    expect(canonicalFeedbackResolved(notice, snapshot())).toBe(true);
    expect(
      canonicalFeedbackResolved(notice, snapshot({ profileRevision: 2 })),
    ).toBe(false);
    expect(
      canonicalFeedbackResolved(notice, snapshot({ profileRevision: null })),
    ).toBe(false);
    expect(
      canonicalFeedbackResolved(notice, snapshot({ accountId: "account-b" })),
    ).toBe(false);
    expect(
      canonicalFeedbackResolved(notice, {
        ...snapshot(),
        account: { state: "uninitialized", pairing: null },
      }),
    ).toBe(false);
  });

  it("requires commit revision and the exact revoked device generation", () => {
    const notice = deviceNotice();
    expect(canonicalFeedbackResolved(notice, snapshot())).toBe(true);
    expect(
      canonicalFeedbackResolved(notice, snapshot({ revision: 7 })),
    ).toBe(false);
    expect(
      canonicalFeedbackResolved(
        notice,
        snapshot({ deviceStatus: "active" }),
      ),
    ).toBe(false);
    expect(
      canonicalFeedbackResolved(
        notice,
        snapshot({ deviceGeneration: 5 }),
      ),
    ).toBe(false);
    expect(
      canonicalFeedbackResolved(notice, snapshot({ includeDevice: false })),
    ).toBe(false);
    expect(
      canonicalFeedbackResolved(notice, snapshot({ accountId: "account-b" })),
    ).toBe(false);
    expect(
      canonicalFeedbackResolved(
        {
          ...notice,
          retry: {
            kind: "refresh-snapshot",
            target: { accountId: "account-b", generation: 8 },
          },
        },
        snapshot(),
      ),
    ).toBe(false);
  });

  it("never canonically resolves explicit-only or unsupported feedback", () => {
    const openIntent: FeedbackNotice = {
      ...profileNotice(),
      owner: {
        accountId: "account-a",
        surface: "route",
        targetId: "open-intent",
        generation: 2,
      },
      placement: "route",
      message: "open-intent-rejected",
      code: "invalid-path",
      retry: null,
      policy: {
        durability: "persistent",
        dismissal: "explicit-only",
      },
    };
    const network: FeedbackNotice = {
      ...openIntent,
      owner: {
        accountId: "account-a",
        surface: "account",
        targetId: "device-network-refresh",
        generation: 8,
      },
      placement: "account",
      message: "device-network-refresh-degraded",
      code: "device_network_refresh_degraded",
    };
    expect(canonicalFeedbackResolved(openIntent, snapshot())).toBe(false);
    expect(canonicalFeedbackResolved(network, snapshot())).toBe(false);
  });
});
