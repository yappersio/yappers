import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import { SnapshotOwner } from "../../app/bootstrap/SnapshotOwner";
import { I18nProvider } from "../../i18n/I18nProvider";
import { DevicesRoute } from "./DevicesRoute";
import type { DevicesProjection } from "./deviceModel";
import type { CurrentDeviceRevocation } from "../../bridge/deviceRevocationBridge";
let proof: CurrentDeviceRevocation | null = null;
vi.mock("./deviceRevocationState", () => ({ useDeviceRevocation: () => proof,
  deviceRevocationState: { start: vi.fn(), stop: vi.fn(), refresh: vi.fn() } }));
const projection: DevicesProjection = { accountId: "a", localDeviceId: "b", localDeviceGeneration: 1,
  isAdmin: true, manifestId: "old", devices: ["b", "c"].map((deviceId) => ({ deviceId, deviceGeneration: 1,
    isLocal: deviceId === "b", status: "active", irohEndpointId: null, name: null, platform: null,
    addedAtMs: null, lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false })) };
const render = () => renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}>
  <MemoryRouter><SnapshotOwner><DevicesRoute projection={projection} /></SnapshotOwner></MemoryRouter></I18nProvider>);
describe("Devices with fresh local revocation proof", () => {
  it("replaces stale connection/map activity and pairing actions with the recoverable explanation", () => {
    proof = { accountId: "a", localDeviceId: "b", localDeviceGeneration: 1, sessionId: "1", networkGeneration: "2",
      revoked: true, reason: "device_revoked" };
    const html = render();
    expect(html).toContain("data-device-revoked"); expect(html).toContain("Use your recovery words or another device to get back in");
    expect(html).not.toContain('data-scope="connected-peers"');
    expect(html).not.toContain('data-focus-origin="device-pair-trigger"');
    expect(html).not.toContain('data-focus-origin="device-admin-trigger"');
  });
  it("does not suppress current device actions for an old generation's proof", () => {
    proof = { accountId: "a", localDeviceId: "b", localDeviceGeneration: 2, sessionId: "1", networkGeneration: "2",
      revoked: true, reason: "device_revoked" };
    const html = render();
    expect(html).not.toContain("data-device-revoked"); expect(html).toContain('data-scope="connected-peers"');
  });
});
