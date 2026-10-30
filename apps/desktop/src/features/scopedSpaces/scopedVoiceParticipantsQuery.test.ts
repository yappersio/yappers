import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedVoiceParticipants,
  type ScopedVoiceParticipant,
} from "../../bridge/scopedVoiceBridge";

import { scopedVoiceParticipantsKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import {
  fetchScopedVoiceParticipants,
  refreshCachedScopedVoiceParticipants,
} from "./scopedVoiceParticipantsQuery";

vi.mock("../../bridge/scopedVoiceBridge", () => ({
  scopedVoiceParticipants: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const KEY = scopedVoiceParticipantsKey(SPACE_ID, CHANNEL_ID);

const PARTICIPANT: ScopedVoiceParticipant = { video: false,
  accountId: "3".repeat(64),
  displayName: null,
  deviceId: "4".repeat(64),
  muted: false,
  deafened: false,
  sinceMs: 1,
  isLocal: false,
  link: { state: "dialing" },
  blocked: false,
};

beforeEach(() => {
  vi.mocked(scopedVoiceParticipants).mockReset();
});

describe("fetchScopedVoiceParticipants", () => {
  it("caches the channel's participants under its own key", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedVoiceParticipants).mockResolvedValue({ participants: [PARTICIPANT] });
    await fetchScopedVoiceParticipants(store, SPACE_ID, CHANNEL_ID);
    expect(scopedVoiceParticipants).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID);
    expect(store.getState().entries[KEY]).toMatchObject({
      kind: "voiceParticipants",
      status: "ready",
      participants: [PARTICIPANT],
    });
  });

  it("keeps the participants it had when a refresh fails, with the refusal's code", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedVoiceParticipants).mockResolvedValue({ participants: [PARTICIPANT] });
    await fetchScopedVoiceParticipants(store, SPACE_ID, CHANNEL_ID);
    vi.mocked(scopedVoiceParticipants).mockRejectedValue({ code: "scoped_no_channel_access" });
    await fetchScopedVoiceParticipants(store, SPACE_ID, CHANNEL_ID);
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "error",
      errorCode: "scoped_no_channel_access",
      participants: [PARTICIPANT],
    });
  });
});

describe("refreshCachedScopedVoiceParticipants", () => {
  it("refetches only a channel whose participants are cached", async () => {
    const store = createScopedSpaceQueryStore();
    refreshCachedScopedVoiceParticipants(store, SPACE_ID, CHANNEL_ID);
    expect(scopedVoiceParticipants).not.toHaveBeenCalled();

    vi.mocked(scopedVoiceParticipants).mockResolvedValue({ participants: [] });
    await fetchScopedVoiceParticipants(store, SPACE_ID, CHANNEL_ID);
    refreshCachedScopedVoiceParticipants(store, SPACE_ID, CHANNEL_ID);
    expect(scopedVoiceParticipants).toHaveBeenCalledTimes(2);
  });
});
