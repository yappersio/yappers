// Rendered with `renderToStaticMarkup` (no effects, no live interaction): the panel's words and
// structure. The confirmation the Revoke button asks through is covered by deviceRevoke.test.ts.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { DeviceSnapshot } from "../../bridge/backend";
import { formatDateTime } from "../../i18n/format";
import { I18nProvider } from "../../i18n/I18nProvider";
import {
  byRole,
  hasPart,
  isExpanded,
  parseMarkup,
  textContent,
  type MarkupNode,
} from "../../test/markup";
import { DeviceInspector } from "./DeviceInspector";
import type { DevicesProjection } from "./deviceModel";

function device(
  deviceId: string,
  status: DeviceSnapshot["status"],
  isLocal: boolean,
  irohEndpointId: string | null = null,
  details: Partial<DeviceSnapshot> = {},
): DeviceSnapshot {
  return {
    deviceId,
    deviceGeneration: 3,
    status,
    isLocal,
    irohEndpointId,
    name: null, platform: null, addedAtMs: null, lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false,
    ...details,
  };
}

function projection(devices: DeviceSnapshot[], isAdmin = true): DevicesProjection {
  return {
    accountId: "account-1",
    localDeviceId: "local",
    localDeviceGeneration: 3,
    isAdmin,
    manifestId: "manifest-9",
    devices,
  };
}

const REMOTE = device("remote", "active", false, "endpoint-remote");
const LOCAL = device("local", "active", true);

function render(
  devices: DeviceSnapshot[],
  target: string,
  { isAdmin = true, locale = "en" }: { isAdmin?: boolean; locale?: "en" | "tr" } = {},
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <DeviceInspector
        projection={projection(devices, isAdmin)}
        target={{ deviceId: target, deviceGeneration: 3 }}
        sessionId={1}
        onClose={() => undefined}
      />
    </I18nProvider>,
  );
}

function findAll(
  node: MarkupNode,
  predicate: (node: MarkupNode) => boolean,
  out: MarkupNode[] = [],
): MarkupNode[] {
  if (node.tag !== "#text" && predicate(node)) out.push(node);
  for (const child of node.children) findAll(child, predicate, out);
  return out;
}


/** The text inside the collapsed "Technical details" region, and the text of everything else. */
function splitText(html: string): { technical: string; visible: string } {
  const root = parseMarkup(html);
  const [region] = findAll(
    root,
    (node) => node.attrs["data-scope"] === "disclosure" && node.attrs["data-part"] === "content",
  );
  expect(region).toBeDefined();
  const technical = textContent(region);
  return { technical, visible: textContent(root).replace(technical, "") };
}

describe("DeviceInspector", () => {
  it("sits on the sheet's panel inset, under its own title", () => {
    const html = render([LOCAL, REMOTE], "remote");
    expect(hasPart(html, "sheet", "panel")).toBe(true);
    const heading = byRole(html, "heading", "Another device");
    expect(heading?.attrs.id).toBe("device-inspector-title");
  });


  it("names a platform the way its makers do, and leaves an unlisted one as it came", () => {
    const shown = (platform: string): string =>
      splitText(render([device("local", "active", true, null, { platform })], "local")).visible;
    expect(shown("macos")).toContain("macOS");
    expect(shown("linux")).toContain("Linux");
    expect(shown("ios")).toContain("iOS");
    expect(shown("freebsd")).toContain("freebsd");
  });

  it("never names a device by its id", () => {
    const longId = "ed5c016a3f8b9c2d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5";
    const html = render([LOCAL, device(longId, "active", false)], longId);
    expect(byRole(html, "heading", "Another device")).not.toBeNull();
    expect(splitText(html).visible).not.toContain("ed5c016");
    // The whole id is still there, in Technical details, for copying.
    expect(splitText(html).technical).toContain(longId);
  });

  it("marks the device in use as This device", () => {
    const { visible } = splitText(render([LOCAL, REMOTE], "local"));
    expect(visible).toContain("This device");
    expect(visible).not.toContain("Device local");
  });

  it("offers Rename on this device's details only", () => {
    expect(byRole(render([LOCAL, REMOTE], "local"), "button", "Rename")).not.toBeNull();
    expect(byRole(render([LOCAL, REMOTE], "remote"), "button", "Rename")).toBeNull();
  });

  it("folds the ids and the key version into collapsed Technical details", () => {
    const html = render([LOCAL, REMOTE], "remote");
    expect(isExpanded(html, "Technical details")).toBe(false);
    const { technical, visible } = splitText(html);
    for (const label of ["Device id", "Network id", "Key version", "Device list id"]) {
      expect(technical).toContain(label);
      expect(visible).not.toContain(label);
    }
    expect(technical).toContain("3");
  });

  it("says the endpoint is not available when the device has none", () => {
    const { technical } = splitText(render([LOCAL, REMOTE], "local"));
    expect(technical).toContain("Not available");
  });

  it("explains Revoke in one sentence and offers it for an active remote device", () => {
    const html = render([LOCAL, REMOTE], "remote");
    expect(html).toContain(
      "Signs this device out. It can&#x27;t read new messages or act for you.",
    );
    expect(byRole(html, "button", "Revoke device")).not.toBeNull();
    expect(html).toContain('data-variant="danger"');
  });

  it("offers no Revoke for this device, a removed one or without admin, and says why", () => {
    const own = render([LOCAL, REMOTE], "local");
    expect(byRole(own, "button", "Revoke device")).toBeNull();
    expect(own).toContain("You are using this device, so it can&#x27;t be revoked from here.");

    const removed = render([LOCAL, device("gone", "revoked", false)], "gone");
    expect(byRole(removed, "button", "Revoke device")).toBeNull();
    expect(removed).toContain("This device was signed out of your account.");

    const noAdmin = render([LOCAL, REMOTE], "remote", { isAdmin: false });
    expect(byRole(noAdmin, "button", "Revoke device")).toBeNull();
    expect(noAdmin).toContain(
      "To remove devices, enable administration on this device with your recovery words.",
    );
    expect(byRole(noAdmin, "button", "Enable admin")).not.toBeNull();
  });

  it("shows where a removal stands and offers Retry when it failed", () => {
    const failed = device("remote", "active", false, "endpoint-remote", { removal: "failed" });
    const html = render([LOCAL, failed], "remote");
    const { visible } = splitText(html);
    expect(visible).toContain("Removal didn");
    expect(visible).toContain("finish");
    expect(byRole(html, "button", "Retry removal")).not.toBeNull();

    const noAdmin = render([LOCAL, failed], "remote", { isAdmin: false });
    expect(byRole(noAdmin, "button", "Retry removal")).toBeNull();
  });

  it("does not offer Retry while a removal still runs", () => {
    const publishing = device("remote", "active", false, "endpoint-remote", { removal: "publishing" });
    const html = render([LOCAL, publishing], "remote");
    expect(splitText(html).visible).toContain("Finishing the removal");
    expect(byRole(html, "button", "Retry removal")).toBeNull();
  });

  it("shows a non-current device's added date, platform and last seen when known, omitting unknown rows", () => {
    const addedAtMs = Date.UTC(2025, 2, 14, 9, 30);
    const lastActiveAtMs = Date.UTC(2025, 2, 15, 10, 15);
    const known = device("remote", "active", false, "endpoint-remote", {
      name: "omarchy",
      platform: "linux",
      addedAtMs,
      lastActiveAtMs,
    });
    const { visible } = splitText(render([LOCAL, known], "remote"));
    expect(visible).toContain("omarchy");
    expect(visible).toContain("Platform");
    expect(visible).toContain("Linux");
    expect(visible).toContain("Added");
    expect(visible).toContain(formatDateTime(addedAtMs, "en"));
    expect(visible).toContain("Last seen");
    expect(visible).toContain(formatDateTime(lastActiveAtMs, "en"));

    const unknown = splitText(render([LOCAL, REMOTE], "remote")).visible;
    expect(unknown).not.toContain("Platform");
    expect(unknown).not.toContain("Added");
    expect(unknown).not.toContain("Last seen");
  });

  it("shows a plain not-found state once the device leaves the account snapshot", () => {
    const html = render([LOCAL], "remote");
    expect(html).toContain("Device not found");
    expect(html).toContain("This device is no longer in your account&#x27;s device list.");
    expect(byRole(html, "button", "Revoke device")).toBeNull();
    expect(byRole(html, "button", "Close device details")).not.toBeNull();
  });

  it("draws no second header or close when embedded in the phone's one side panel", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <DeviceInspector
          projection={projection([LOCAL, REMOTE])}
          target={{ deviceId: "remote", deviceGeneration: 3 }}
          sessionId={1}
          onClose={() => undefined}
          embedded
        />
      </I18nProvider>,
    );
    expect(html).not.toContain("device-inspector-header");
    expect(html).not.toContain("device-inspector-title");
    expect(byRole(html, "button", "Close device details")).toBeNull();
    expect(byRole(html, "button", "Revoke device")).not.toBeNull();
    expect(html).toContain("Device id");
  });

  it("shows the roster's fallback name in the embedded phone facts for an unnamed device", () => {
    const first = device("first", "active", false);
    const second = device("second", "active", false);
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <DeviceInspector
          projection={projection([LOCAL, first, second])}
          target={{ deviceId: "second", deviceGeneration: 3 }}
          sessionId={1}
          onClose={() => undefined}
          embedded
        />
      </I18nProvider>,
    );
    expect(html).toContain("Another device 2");
    expect(html).toContain("Name");
  });


  it("speaks plain Turkish, with no generation or projection words", () => {
    const html = render([LOCAL, REMOTE], "remote", { locale: "tr" });
    expect(html).toContain("Di\u011fer cihaz");
    expect(html).toContain("Durum");
    expect(html).toContain("Teknik ayr\u0131nt\u0131lar");
    expect(html).toContain("Anahtar s\u00fcr\u00fcm\u00fc");
    expect(byRole(html, "button", "Cihaz\u0131 kald\u0131r")).not.toBeNull();
    expect(html).toContain("Oturumu kapanır");
    expect(textContent(parseMarkup(html))).not.toMatch(/nesil|projeksiyon|yetki/i);
  });
});
