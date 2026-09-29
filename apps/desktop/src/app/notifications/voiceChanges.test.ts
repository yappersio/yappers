import { describe, expect, it } from "vitest";

import { ALICE, BOB, ME, voiceParticipant } from "./notificationFixtures";
import { voiceChanges } from "./voiceChanges";

const alice = voiceParticipant({ accountId: ALICE, deviceId: "alice-1" });
const bob = voiceParticipant({ accountId: BOB, deviceId: "bob-1" });
const myPhone = voiceParticipant({ accountId: ME, deviceId: "me-2" });
const thisDevice = voiceParticipant({ accountId: ME, deviceId: "me-1", isLocal: true });

describe("voiceChanges", () => {
  it("sets a baseline the first time: a room that is already full is not joining", () => {
    const result = voiceChanges(null, [alice, bob, thisDevice], ME);
    expect(result.joined).toBe(0);
    expect(result.left).toBe(0);
    expect([...result.devices].sort()).toEqual(["alice-1", "bob-1"]);
  });

  it("counts the devices that joined", () => {
    const before = voiceChanges(null, [alice], ME).devices;
    const result = voiceChanges(before, [alice, bob], ME);
    expect(result).toMatchObject({ joined: 1, left: 0 });
  });

  it("counts the devices that left", () => {
    const before = voiceChanges(null, [alice, bob], ME).devices;
    const result = voiceChanges(before, [alice], ME);
    expect(result).toMatchObject({ joined: 0, left: 1 });
  });

  it("counts a swap as one of each", () => {
    const before = voiceChanges(null, [alice], ME).devices;
    expect(voiceChanges(before, [bob], ME)).toMatchObject({ joined: 1, left: 1 });
  });

  it("counts nothing when nobody moved", () => {
    const before = voiceChanges(null, [alice, bob], ME).devices;
    expect(voiceChanges(before, [bob, alice], ME)).toMatchObject({ joined: 0, left: 0 });
  });

  it("leaves out the reader's own devices, this one and another of the account", () => {
    const before = voiceChanges(null, [alice], ME).devices;
    const result = voiceChanges(before, [alice, thisDevice, myPhone], ME);
    expect(result).toMatchObject({ joined: 0, left: 0 });
    expect([...result.devices]).toEqual(["alice-1"]);
  });

  it("leaves out participants the reader blocked", () => {
    const blocked = voiceParticipant({ accountId: BOB, deviceId: "bob-1", blocked: true });
    const before = voiceChanges(null, [alice], ME).devices;
    expect(voiceChanges(before, [alice, blocked], ME)).toMatchObject({ joined: 0, left: 0 });
  });

  it("counts two devices of one friend as two", () => {
    const second = voiceParticipant({ accountId: ALICE, deviceId: "alice-2" });
    const before = voiceChanges(null, [], ME).devices;
    expect(voiceChanges(before, [alice, second], ME).joined).toBe(2);
  });
});
