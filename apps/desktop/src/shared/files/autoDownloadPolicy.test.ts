import { describe, expect, it, vi, afterEach } from "vitest";
import { memoryStorage, useSlot } from "../../test/scopedStorage";
import {
  automaticPhotoAllowed,
  type MobileNetworkKind, type PhotoAutoDownload,
} from "./autoDownloadPolicy";

const KEY = "yappers.auto-download.photos.v1";
const transports: MobileNetworkKind[] = ["wifi", "cellular", "other", "offline", "unknown"];
const phone = (policy: PhotoAutoDownload, trustedSender: boolean) =>
  transports.map((network) => automaticPhotoAllowed(policy, { mobile: true, network, trustedSender }));

describe("automatic photo downloads", () => {
  it("from everyone: any live connection, an unidentified one (iOS) included, never offline", () => {
    expect(phone("everyone", false)).toEqual([true, true, true, false, true]);
  });
  it("friends and Spaces: a stranger's DM photo waits for a tap", () => {
    expect(phone("trusted", true)).toEqual([true, true, true, false, true]);
    expect(phone("trusted", false)).toEqual([false, false, false, false, false]);
  });
  it("only on Wi-Fi: trusted senders over Wi-Fi alone on a phone, trusted senders on a desktop", () => {
    expect(phone("wifi", true)).toEqual([true, false, false, false, false]);
    expect(phone("wifi", false)).toEqual([false, false, false, false, false]);
    expect(automaticPhotoAllowed("wifi", { mobile: false, network: "unknown", trustedSender: true })).toBe(true);
    expect(automaticPhotoAllowed("wifi", { mobile: false, network: "unknown", trustedSender: false })).toBe(false);
  });
  it("never: nothing downloads on its own", () => {
    expect(phone("never", true)).toEqual([false, false, false, false, false]);
    expect(automaticPhotoAllowed("never", { mobile: false, network: "unknown", trustedSender: true })).toBe(false);
  });
});

describe("transport capability", () => {
  afterEach(() => vi.unstubAllGlobals());
  it("normalizes a saved Wi-Fi choice on iOS or any host without transport detection", async () => {
    const SLOT = "0123456789abcdef";
    useSlot(SLOT, memoryStorage({ [`a.${SLOT}.${KEY}`]: "wifi" }));
    vi.resetModules();
    const { canDetectWifi, photoAutoDownload } = await import("./autoDownloadPolicy");
    vi.stubGlobal("window", {});
    expect(canDetectWifi()).toBe(false);
    expect(photoAutoDownload()).toBe("trusted");
    vi.stubGlobal("window", { HubMobile: { network: () => '{"kind":"wifi"}' } });
    expect(canDetectWifi()).toBe(true);
    expect(photoAutoDownload()).toBe("wifi");
  });
});
