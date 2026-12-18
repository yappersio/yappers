import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { DeviceSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, isChecked } from "../../test/markup";
import { DeviceLedger } from "./DeviceLedger";
import { setHideRemovedDevices } from "./deviceListPreferences";

function device(
  deviceId: string,
  status: DeviceSnapshot["status"],
  isLocal: boolean,
  details: Partial<DeviceSnapshot> = {},
): DeviceSnapshot {
  return {
    deviceId,
    deviceGeneration: 1,
    status,
    isLocal,
    irohEndpointId: null,
    name: null,
    platform: null,
    addedAtMs: null,
    lastActiveAtMs: null,
    unused: false,
    unseenSinceRestore: false,
    inactive: false,
    ...details,
  };
}

function render(accountId: string, devices: DeviceSnapshot[]): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <DeviceLedger
        accountId={accountId}
        devices={devices}
        selected={null}
        onSelect={() => undefined}
      />
    </I18nProvider>,
  );
}

describe("DeviceLedger removed devices checkbox", () => {
  it("hides removed devices by default and shows them once the checkbox is off", () => {
    const devices = [
      device("local", "active", true, { name: "CANER-PC" }),
      device("remote", "active", false, { name: "omarchy" }),
      device("gone", "revoked", false, { name: "Old phone" }),
    ];

    const hiddenAccount = "device-ledger-default";
    const hidden = render(hiddenAccount, devices);
    const hiddenBox = byRole(hidden, "checkbox", "Hide removed devices");
    expect(hiddenBox).not.toBeNull();
    expect(isChecked(hidden, "Hide removed devices")).toBe(true);
    expect(hidden).toContain("omarchy");
    expect(hidden).not.toContain("Old phone");

    const shownAccount = "device-ledger-shown";
    setHideRemovedDevices(shownAccount, false);
    const shown = render(shownAccount, devices);
    const shownBox = byRole(shown, "checkbox", "Hide removed devices");
    expect(shownBox).not.toBeNull();
    expect(isChecked(shown, "Hide removed devices")).toBe(false);
    expect(shown).toContain("Old phone");
    expect(shown).toContain("Removed");
  });
});
