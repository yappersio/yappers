import { beforeEach, describe, expect, it, vi } from "vitest";

const bridge = vi.hoisted(() => ({
  localDeviceDefaultName: vi.fn(),
  renameLocalDevice: vi.fn(),
}));
vi.mock("../../bridge/backend", () => bridge);

import {
  applyChosenPairingDeviceName,
  chosenPairingDeviceName,
  clearPairingDeviceName,
  loadDefaultPairingDeviceName,
  MAX_DEVICE_NAME_LENGTH,
  pairingDeviceNameValue,
  resetPairingDeviceName,
  setPairingDefaultDeviceName,
  setPairingDeviceNameDraft,
  subscribePairingDeviceName,
} from "./pairingDeviceName";

beforeEach(() => {
  resetPairingDeviceName();
  bridge.localDeviceDefaultName.mockReset();
  bridge.renameLocalDevice.mockReset();
});

describe("pairing device name", () => {
  it("prefills the field with the machine's default name", async () => {
    bridge.localDeviceDefaultName.mockResolvedValue("CANER-PC");
    await expect(loadDefaultPairingDeviceName()).resolves.toBe("CANER-PC");
    expect(pairingDeviceNameValue()).toBe("CANER-PC");
    expect(MAX_DEVICE_NAME_LENGTH).toBe(64);
  });

  it("passes a changed name to the rename call after pairing succeeds", async () => {
    const renamed = { revision: 7 };
    bridge.localDeviceDefaultName.mockResolvedValue("CANER-PC");
    await loadDefaultPairingDeviceName();
    setPairingDeviceNameDraft("  My phone  ");
    bridge.renameLocalDevice.mockResolvedValue(renamed);
    await expect(applyChosenPairingDeviceName()).resolves.toBe(renamed);
    expect(bridge.renameLocalDevice).toHaveBeenCalledWith("My phone");
  });

  it("keeps the default when the field is empty or whitespace", async () => {
    bridge.localDeviceDefaultName.mockResolvedValue("CANER-PC");
    await loadDefaultPairingDeviceName();
    setPairingDeviceNameDraft("   ");
    expect(chosenPairingDeviceName()).toBeNull();
    await expect(applyChosenPairingDeviceName()).resolves.toBeNull();
    expect(bridge.renameLocalDevice).not.toHaveBeenCalled();
  });

  it("does not rename when the field still holds the default", async () => {
    setPairingDefaultDeviceName("CANER-PC");
    setPairingDeviceNameDraft(" CANER-PC ");
    await expect(applyChosenPairingDeviceName()).resolves.toBeNull();
    expect(bridge.renameLocalDevice).not.toHaveBeenCalled();
  });

  it("clears the displayed draft on cancel so restarting pairing and completing keeps the default", async () => {
    bridge.localDeviceDefaultName.mockResolvedValue("CANER-PC");
    await loadDefaultPairingDeviceName();
    const seen = vi.fn();
    const unsubscribe = subscribePairingDeviceName(seen);
    setPairingDeviceNameDraft("Work phone");
    expect(pairingDeviceNameValue()).toBe("Work phone");
    // Cancelling clears the one draft the field displays and the completion reads.
    clearPairingDeviceName();
    expect(seen).toHaveBeenCalledTimes(2);
    expect(pairingDeviceNameValue()).toBe("CANER-PC");
    expect(chosenPairingDeviceName()).toBeNull();
    // Restarting pairing and accepting the displayed value without editing renames nothing.
    await expect(applyChosenPairingDeviceName()).resolves.toBeNull();
    expect(bridge.renameLocalDevice).not.toHaveBeenCalled();
    unsubscribe();
    setPairingDeviceNameDraft("Study phone");
    expect(seen).toHaveBeenCalledTimes(2);
  });
});
