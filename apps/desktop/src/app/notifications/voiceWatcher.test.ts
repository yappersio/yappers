import { describe, expect, it } from "vitest";

import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { createHarness, type Harness } from "./notificationHarness";
import { ALICE, BOB, ME, OTHER_SPACE, SPACE, VOICE, voiceParticipant } from "./notificationFixtures";

const alice = voiceParticipant({ accountId: ALICE, deviceId: "alice-1" });
const bob = voiceParticipant({ accountId: BOB, deviceId: "bob-1", displayName: "Bob" });
const thisDevice = voiceParticipant({ accountId: ME, deviceId: "me-1", isLocal: true });
const room = { spaceId: SPACE, channelId: VOICE };

/** The device reads its voice state (not in a channel), then joins the room and reads who is there. */
async function join(harness: Harness, others: ScopedVoiceParticipant[] = [alice]) {
  harness.setVoice(null);
  harness.world.participants = [...others, thisDevice];
  harness.setVoice(room);
  await harness.settle();
}

function sounds(harness: Harness): string[] {
  return harness.sounds.play.mock.calls.map((call) => call[0] as string);
}

describe("this device's own voice cues", () => {
  it("plays the join sound when the device joins a voice channel, and the leave sound when it leaves", async () => {
    const harness = createHarness();
    await harness.start();
    harness.setVoice(null);
    expect(sounds(harness)).toEqual([]);
    harness.setVoice(room);
    expect(sounds(harness)).toEqual(["voiceJoin"]);
    harness.setVoice(null);
    expect(sounds(harness)).toEqual(["voiceJoin", "voiceLeave"]);
    expect(harness.notifier.show).not.toHaveBeenCalled();
  });

  it("stays quiet about a channel the device was already in when the voice state was first read", async () => {
    const harness = createHarness();
    await harness.start();
    harness.setVoice(room);
    await harness.settle();
    expect(sounds(harness)).toEqual([]);
  });

  it("plays the join sound when the device moves to another voice channel", async () => {
    const harness = createHarness();
    await harness.start();
    await join(harness);
    harness.sounds.play.mockClear();
    harness.setVoice({ spaceId: SPACE, channelId: "7".repeat(64) });
    expect(sounds(harness)).toEqual(["voiceJoin"]);
  });

  it("ignores a change of the device's mute or deafen: it is still in the same channel", async () => {
    const harness = createHarness();
    await harness.start();
    await join(harness);
    harness.sounds.play.mockClear();
    harness.voiceStore.getState().applyVoice(999, {
      channel: { joinId: "1".repeat(32), video: false, canShare: true,
        ...room, muted: true, deafened: false },
      mediaActive: true,
      mediaError: null,
      deviceState: "ready",
      pushToTalk: false,
      transmitHeld: false,
      inputDeviceId: null,
      outputDeviceId: null,
      aiNoiseSuppression: true,
      inputSensitivity: 0,
      systemEcho: null,
      call: { forwarded: false, relayingFor: 0, notice: null },
    });
    expect(sounds(harness)).toEqual([]);
  });
});

describe("the other people in the voice channel", () => {
  it("plays the join sound when someone joins", async () => {
    const harness = createHarness();
    await harness.start();
    await join(harness);
    harness.sounds.play.mockClear();
    harness.setParticipants([alice, bob, thisDevice]);
    expect(sounds(harness)).toEqual(["voiceJoin"]);
  });

  it("plays the leave sound when someone leaves", async () => {
    const harness = createHarness();
    await harness.start();
    await join(harness, [alice, bob]);
    harness.sounds.play.mockClear();
    harness.setParticipants([alice, thisDevice]);
    expect(sounds(harness)).toEqual(["voiceLeave"]);
  });

  it("does not take a room that is already full for people joining", async () => {
    const harness = createHarness();
    await harness.start();
    await join(harness, [alice, bob]);
    expect(sounds(harness)).toEqual(["voiceJoin"]);
    expect(harness.fetchVoiceParticipants).toHaveBeenCalledWith(SPACE, VOICE);
  });

  it("does not play for the reader's own other devices", async () => {
    const harness = createHarness();
    await harness.start();
    await join(harness);
    harness.sounds.play.mockClear();
    harness.setParticipants([alice, thisDevice, voiceParticipant({ accountId: ME, deviceId: "me-phone" })]);
    expect(sounds(harness)).toEqual([]);
  });

  it("does not play for a participant the reader blocked", async () => {
    const harness = createHarness();
    await harness.start();
    await join(harness);
    harness.sounds.play.mockClear();
    harness.setParticipants([alice, thisDevice, { ...bob, blocked: true }]);
    expect(sounds(harness)).toEqual([]);
  });

  it("plays nothing for a refresh that changes nothing", async () => {
    const harness = createHarness();
    await harness.start();
    await join(harness);
    harness.sounds.play.mockClear();
    harness.setParticipants([alice, thisDevice]);
    harness.setParticipants([thisDevice, alice]);
    expect(sounds(harness)).toEqual([]);
  });

  it("reads the room afresh when joining, not what an earlier visit cached", async () => {
    const harness = createHarness();
    await harness.start();
    // The room was looked at before the join, with only Alice in it.
    harness.setParticipants([alice]);
    harness.setVoice(null);
    // Bob joined since; the fetch made by joining sees him.
    harness.world.participants = [alice, bob, thisDevice];
    harness.setVoice(room);
    await harness.settle();
    expect(sounds(harness)).toEqual(["voiceJoin"]);
  });

  it("does not take the cached room for a fresh read while the join's own read is on its way", async () => {
    const harness = createHarness();
    await harness.start();
    harness.setVoice(null);
    harness.setParticipants([alice]);
    let land: () => void = () => undefined;
    harness.fetchVoiceParticipants.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          land = () => {
            harness.setParticipants([alice, bob, thisDevice]);
            resolve();
          };
        }),
    );
    harness.setVoice(room);
    // Anything else the query store does meanwhile must not make the old cache the baseline.
    harness.setChannels(SPACE, []);
    harness.sounds.play.mockClear();
    land();
    await harness.settle();
    expect(sounds(harness)).toEqual([]);
  });

  it("plays nothing for the channel the device has left", async () => {
    const harness = createHarness();
    await harness.start();
    await join(harness);
    harness.setVoice(null);
    harness.sounds.play.mockClear();
    harness.setParticipants([]);
    expect(sounds(harness)).toEqual([]);
  });

  it("does not play for a channel of another Space", async () => {
    const harness = createHarness();
    await harness.start();
    await join(harness);
    harness.sounds.play.mockClear();
    harness.queryStore.getState().replace(`voiceParticipants:${OTHER_SPACE}:${VOICE}`, {
      kind: "voiceParticipants",
      spaceId: OTHER_SPACE,
      channelId: VOICE,
      status: "ready",
      participants: [alice, bob],
      requestGeneration: 500,
      errorCode: null,
    });
    expect(sounds(harness)).toEqual([]);
  });
});

describe("what silences the voice cues", () => {
  it("is Do Not Disturb", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ doNotDisturb: true });
    await harness.start();
    await join(harness);
    harness.setParticipants([alice, bob, thisDevice]);
    harness.setVoice(null);
    expect(sounds(harness)).toEqual([]);
  });

  it("is a muted Space", async () => {
    const harness = createHarness();
    harness.preferences.getState().setSpaceMuted(SPACE, true);
    await harness.start();
    await join(harness);
    harness.setParticipants([alice, bob, thisDevice]);
    expect(sounds(harness)).toEqual([]);
  });

  it("is having the sounds off", async () => {
    const harness = createHarness();
    harness.preferences.getState().update({ sounds: false });
    await harness.start();
    await join(harness);
    harness.setParticipants([alice, bob, thisDevice]);
    expect(sounds(harness)).toEqual([]);
  });

  it("does not depend on the window: a call is heard in a focused window too", async () => {
    const harness = createHarness();
    await harness.start();
    harness.world.focused = true;
    harness.world.open = { kind: "channel", spaceId: SPACE, channelId: VOICE };
    await join(harness);
    harness.setParticipants([alice, bob, thisDevice]);
    expect(sounds(harness)).toEqual(["voiceJoin", "voiceJoin"]);
  });
});

describe("the voice watcher's run", () => {
  it("stops watching with the engine", async () => {
    const harness = createHarness();
    await harness.start();
    await join(harness);
    harness.engine.stop();
    harness.sounds.play.mockClear();
    harness.setParticipants([alice, bob, thisDevice]);
    harness.setVoice(null);
    expect(sounds(harness)).toEqual([]);
  });
});
