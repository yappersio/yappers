// Rendered with `renderToStaticMarkup` (no effects, no live interaction):
// this covers the route's branch selection (unavailable, only-this-device,
// the anomaly, the ready ledger and map) and the admin-gated primary
// action, not clicks (a browser check covers selecting a device and the
// revoke flow; kept in the scratchpad for the reviewers).

import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { SnapshotOwner } from "../../app/bootstrap/SnapshotOwner";
import type { DeviceSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";
import { DevicesRoute } from "./DevicesRoute";
import { deviceLinkMap, type DevicesProjection } from "./deviceModel";

function device(
  deviceId: string,
  deviceGeneration: number,
  status: DeviceSnapshot["status"],
  isLocal: boolean,
): DeviceSnapshot {
  return {
    deviceId,
    deviceGeneration,
    status,
    isLocal,
    irohEndpointId: null,
    name: null,
    platform: null,
    addedAtMs: null,
    lastActiveAtMs: null,
  };
}

function projection(overrides: Partial<DevicesProjection> = {}): DevicesProjection {
  return {
    accountId: "account-1",
    localDeviceId: "local",
    localDeviceGeneration: 1,
    isAdmin: true,
    manifestId: "manifest-9",
    devices: [device("local", 1, "active", true), device("b", 1, "active", false)],
    ...overrides,
  };
}

function render(element: ReactElement, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <SnapshotOwner>{element}</SnapshotOwner>
    </I18nProvider>,
  );
}

describe("DevicesRoute", () => {
  it("shows the unavailable state and a Refresh action when the projection is null (F-05)", () => {
    const html = render(<DevicesRoute projection={null} />);
    expect(html).toContain("Devices aren&#x27;t available yet");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(hasPart(html, "devices-header", "title")).toBe(true);
  });

  it("renders the ledger and the device map once the projection is ready", () => {
    const html = render(<DevicesRoute projection={projection()} />);
    expect(html).toContain("Your devices");
    expect(html).toContain("This device");
    expect(byRole(html, "button", "Pair device")).not.toBeNull();
    // Devices with a real backend state never fabricate a spatial position beyond this static box.
    expect(html).toContain("device-map-canvas");
  });

  it("lists a device by its name and state, with no generation or endpoint words", () => {
    const html = render(<DevicesRoute projection={projection()} />);
    const row = byRole(html, "button", "Open details for Device b");
    expect(row).not.toBeNull();
    expect(html).not.toMatch(/generation|endpoint|projected/i);
  });

  it("offers Enable administration instead of Pair when this account holds no admin device", () => {
    const html = render(<DevicesRoute projection={projection({ isAdmin: false })} />);
    expect(byRole(html, "button", "Enable administration")).not.toBeNull();
    expect(byRole(html, "button", "Pair device")).toBeNull();
  });

  it("shows the only-this-device empty state with a Pair action once nothing else is paired", () => {
    const html = render(
      <DevicesRoute projection={projection({ devices: [device("local", 1, "active", true)] })} />,
    );
    expect(html).toContain("Just this device so far");
    expect(byRole(html, "button", "Pair device")).not.toBeNull();
  });

  it("shows the projection anomaly's own empty state when the local device is absent from its own list", () => {
    const html = render(
      <DevicesRoute projection={projection({ devices: [device("b", 1, "active", false)] })} />,
    );
    expect(html).toContain("This device isn&#x27;t listed");
  });

  it("shows a revoked device as Removed, not as a cutoff explanation", () => {
    const html = render(
      <DevicesRoute
        projection={projection({
          devices: [
            device("local", 1, "active", true),
            device("b", 1, "revoked", false),
          ],
        })}
      />,
    );
    expect(html).toContain(">Removed<");
    expect(html).not.toContain("cutoff");
  });

  it("speaks Turkish", () => {
    const html = render(<DevicesRoute projection={null} />, "tr");
    expect(html).toContain("Cihazlar hen\u00fcz kullan\u0131lam\u0131yor");
  });

  it("speaks Turkish in the ready ledger, without the old developer words", () => {
    const html = render(<DevicesRoute projection={projection()} />, "tr");
    expect(html).toContain("Cihazlar\u0131n");
    expect(html).not.toMatch(/nesil|projeksiyon/i);
  });
});

describe("the device link map", () => {
  it("claims no path and no live link for any device, even one with an endpoint", () => {
    const withEndpoint = { ...device("b", 1, "active", false), irohEndpointId: "endpoint-b" };
    const map = deviceLinkMap(
      [device("local", 1, "active", true), withEndpoint, device("c", 2, "inactive", false)],
      "This device",
      (entry) => entry.deviceId,
    );
    expect(map.nodes.map((node) => node.kind)).toEqual(["self", "device", "device"]);
    expect(map.edges).toHaveLength(2);
    expect(map.edges.every((edge) => edge.path === null && !edge.live)).toBe(true);
  });
});
