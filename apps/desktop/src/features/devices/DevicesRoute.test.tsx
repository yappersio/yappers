// Rendered with `renderToStaticMarkup` (no effects, no live interaction):
// this covers the route's branch selection (unavailable, only-this-device,
// the anomaly, the ready ledger and map) and the admin-gated primary
// action, not clicks (a browser check covers selecting a device and the
// revoke flow; kept in the scratchpad for the reviewers).

import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";

import { SnapshotOwner } from "../../app/bootstrap/SnapshotOwner";
import type { DeviceSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, isChecked } from "../../test/markup";
import { DevicesRoute } from "./DevicesRoute";
import { DeviceRemovalNotice } from "./DeviceRemovalNotice";
import { setHideRemovedDevices } from "./deviceListPreferences";
import type { DevicesProjection } from "./deviceModel";

function device(
  deviceId: string,
  deviceGeneration: number,
  status: DeviceSnapshot["status"],
  isLocal: boolean,
  details: Partial<DeviceSnapshot> = {},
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
    lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false,
    ...details,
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
      <MemoryRouter>
        <SnapshotOwner>{element}</SnapshotOwner>
      </MemoryRouter>
    </I18nProvider>,
  );
}

describe("DevicesRoute", () => {
  it.each(["Android", "iPhone"])("renders the ledger in the %s page, outside the navigation drawer", (userAgent) => {
    vi.stubGlobal("navigator", { userAgent });
    try {
      const devices = [device("local", 1, "active", true), device("mac", 1, "active", false, { name: "My MacBook" })];
      const page = render(<DevicesRoute projection={projection({ devices })} />).split("<main")[1].split("</main>")[0];
      expect(page).toContain("device-ledger-list");
      expect(page).toContain("My MacBook");
      expect(page).toContain("This device");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("shows the unavailable state and a Refresh action when the projection is null (F-05)", () => {
    const html = render(<DevicesRoute projection={null} />);
    expect(html).toContain("Devices aren&#x27;t available yet");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(hasPart(html, "devices-header", "title")).toBe(true);
  });

  it("renders the ledger and the network view once the projection is ready", () => {
    const html = render(<DevicesRoute projection={projection()} />);
    expect(html).toContain("Your devices");
    expect(html).toContain("This device");
    expect(byRole(html, "button", "Pair device")).not.toBeNull();
    expect(html).toContain('data-scope="devices-network"');
  });

  it("lists a device by its name and state, with no generation or endpoint words", () => {
    const html = render(<DevicesRoute projection={projection()} />);
    const row = byRole(html, "button", "Open details for Another device");
    expect(row).not.toBeNull();
    expect(html).not.toMatch(/generation|endpoint|projected/i);
  });

  it("offers Enable administration instead of Pair when this account holds no admin device", () => {
    const html = render(<DevicesRoute projection={projection({ isAdmin: false })} />);
    expect(byRole(html, "button", "Enable admin")).not.toBeNull();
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

  it("hides a revoked device from Your devices by default, shows it as Removed when off, and keeps the archive", () => {
    const ledger = (html: string) => {
      const match = /<section class="device-ledger"[\s\S]*?<\/section>/.exec(html);
      expect(match).not.toBeNull();
      return match![0];
    };
    const archive = (html: string) => {
      const match = /<div class="device-map-archive"[\s\S]*?<\/div>/.exec(html);
      expect(match).not.toBeNull();
      return match![0];
    };
    const revoked = () => projection({
      devices: [device("local", 1, "active", true), device("b", 1, "revoked", false)],
    });
    setHideRemovedDevices("account-1", true);
    const hidden = render(<DevicesRoute projection={revoked()} />);
    expect(ledger(hidden)).not.toContain(">Removed<");
    expect(isChecked(hidden, "Hide removed devices")).toBe(true);
    // The connection map's separate archive still names the revoked device.
    expect(archive(hidden)).toContain("Removed devices");
    expect(archive(hidden)).toContain(">Removed<");

    setHideRemovedDevices("account-1", false);
    try {
      const html = render(<DevicesRoute projection={revoked()} />);
      expect(ledger(html)).toContain(">Removed<");
      expect(ledger(html)).not.toContain("cutoff");
      expect(isChecked(html, "Hide removed devices")).toBe(false);
      expect(archive(html)).toContain(">Removed<");
    } finally {
      setHideRemovedDevices("account-1", true);
    }
  });

  it("shows where a background removal stands on its own row", () => {
    const html = render(
      <DevicesRoute
        projection={projection({
          devices: [
            device("local", 1, "active", true),
            device("b", 1, "active", false, { removal: "removing" }),
          ],
        })}
      />,
    );
    expect(html).toContain("Removing");
    expect(byRole(html, "button", "Open details for Another device Removing…")).not.toBeNull();
  });

  it("lists a device removal with its state on the phone's Devices page", () => {
    const html = render(
      <DeviceRemovalNotice
        devices={[device("b", 1, "active", false, { removal: "failed" })]}
        onSelect={() => undefined}
      />,
    );
    expect(html).toContain("Another device");
    expect(html).toContain("Removal didn");
  });

  it("speaks Turkish", () => {
    const html = render(<DevicesRoute projection={null} />, "tr");
    expect(html).toContain("Cihazlar hen\u00fcz haz\u0131r de\u011fil");
  });

  it("speaks Turkish in the ready ledger, without the old developer words", () => {
    const html = render(<DevicesRoute projection={projection()} />, "tr");
    expect(html).toContain("Cihazlar\u0131n");
    expect(html).not.toMatch(/nesil|projeksiyon/i);
  });
});
