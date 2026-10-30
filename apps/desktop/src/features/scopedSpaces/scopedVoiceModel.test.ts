import { describe, expect, it } from "vitest";

import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";

import {
  orderedScopedVoiceParticipants,
  scopedVoiceDeviceKey,
  scopedVoiceLinkNotice,
  scopedVoiceSpeakingKeys,
  scopedVoiceToggledFlags,
} from "./scopedVoiceModel";

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const OTHER_CHANNEL_ID = "3".repeat(64);
const ACCOUNT_ID = "4".repeat(64);
const DEVICE_ID = "5".repeat(64);

function participant(overrides: Partial<ScopedVoiceParticipant> = {}): ScopedVoiceParticipant {
  return { video: false,
    accountId: ACCOUNT_ID,
    displayName: null,
    deviceId: DEVICE_ID,
    muted: false,
    deafened: false,
    sinceMs: 10,
    isLocal: false,
    link: null,
    blocked: false,
    ...overrides,
  };
}

describe("scopedVoiceSpeakingKeys", () => {
  const speakers = {
    spaceId: SPACE_ID,
    channelId: CHANNEL_ID,
    speakers: [{ accountId: ACCOUNT_ID, deviceId: DEVICE_ID }],
  };

  it("keys the devices speaking in their own channel", () => {
    const keys = scopedVoiceSpeakingKeys(speakers, SPACE_ID, CHANNEL_ID);
    expect(keys.has(scopedVoiceDeviceKey(ACCOUNT_ID, DEVICE_ID))).toBe(true);
    expect(keys.size).toBe(1);
  });

  it("has nobody speaking in any other channel or outside one", () => {
    expect(scopedVoiceSpeakingKeys(speakers, SPACE_ID, OTHER_CHANNEL_ID).size).toBe(0);
    expect(
      scopedVoiceSpeakingKeys({ spaceId: null, channelId: null, speakers: [] }, SPACE_ID, CHANNEL_ID)
        .size,
    ).toBe(0);
  });
});

describe("scopedVoiceLinkNotice", () => {
  it("warns only for a link connected through a relay", () => {
    expect(scopedVoiceLinkNotice({ state: "connected", path: "relayed", initiator: true })).toBe(
      "relayed",
    );
    expect(
      scopedVoiceLinkNotice({ state: "connected", path: "direct", initiator: false }),
    ).toBeNull();
    expect(
      scopedVoiceLinkNotice({ state: "connected", path: "unknown", initiator: false }),
    ).toBeNull();
  });

  it("shows a link still dialing or awaiting its peer as connecting, never as a warning", () => {
    expect(scopedVoiceLinkNotice({ state: "dialing" })).toBe("connecting");
    expect(scopedVoiceLinkNotice({ state: "awaiting_peer" })).toBe("connecting");
  });

  it("treats every retrying link alike, as reconnecting", () => {
    expect(scopedVoiceLinkNotice({ state: "retrying", reason: "failed" })).toBe("reconnecting");
    expect(scopedVoiceLinkNotice({ state: "retrying", reason: "busy" })).toBe("reconnecting");
  });

  it("says nothing for a row with no link", () => {
    expect(scopedVoiceLinkNotice(null)).toBeNull();
  });
});

describe("scopedVoiceToggledFlags", () => {
  it("toggles mute alone while not deafened", () => {
    expect(scopedVoiceToggledFlags("mute", { muted: false, deafened: false }, false)).toEqual({
      muted: true,
      deafened: false,
    });
    expect(scopedVoiceToggledFlags("mute", { muted: true, deafened: false }, false)).toEqual({
      muted: false,
      deafened: false,
    });
  });

  it("mutes when deafening and restores the earlier mute when undeafening", () => {
    expect(scopedVoiceToggledFlags("deafen", { muted: false, deafened: false }, false)).toEqual({
      muted: true,
      deafened: true,
    });
    expect(scopedVoiceToggledFlags("deafen", { muted: true, deafened: true }, false)).toEqual({
      muted: false,
      deafened: false,
    });
    expect(scopedVoiceToggledFlags("deafen", { muted: true, deafened: true }, true)).toEqual({
      muted: true,
      deafened: false,
    });
  });

  it("undeafens when unmuting a deafened device", () => {
    expect(scopedVoiceToggledFlags("mute", { muted: true, deafened: true }, true)).toEqual({
      muted: false,
      deafened: false,
    });
  });
});

describe("orderedScopedVoiceParticipants", () => {
  it("puts this device first, then the others by how long they have taken part", () => {
    const early = participant({ deviceId: "6".repeat(64), sinceMs: 1 });
    const late = participant({ deviceId: "7".repeat(64), sinceMs: 30 });
    const local = participant({ deviceId: "8".repeat(64), sinceMs: 20, isLocal: true });
    expect(orderedScopedVoiceParticipants([late, local, early])).toEqual([local, early, late]);
  });
});
