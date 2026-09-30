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
    name: null, platform: null, addedAtMs: null, lastActiveAtMs: null,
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

/** The labels of the panel's first list of facts: the status and what this machine knows. */
function factLabels(html: string): string[] {
  const [facts] = findAll(parseMarkup(html), (node) => node.tag === "dl");
  expect(facts).toBeDefined();
  return findAll(facts, (node) => node.tag === "dt").map((label) => textContent(label));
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
    const heading = byRole(html, "heading", "Device remote");
    expect(heading?.attrs.id).toBe("device-inspector-title");
  });

  it("shows a remote device's name and status, and none of the developer words", () => {
    const html = render([LOCAL, REMOTE], "remote");
    const { visible } = splitText(html);
    expect(visible).toContain("Device remote");
    expect(visible).toContain("Status");
    expect(visible).toContain("Active");
    expect(visible).not.toContain("This device");
    const words = textContent(parseMarkup(html));
    expect(words).not.toMatch(/generation|governance|iroh|snapshot|projected/i);
  });

  it("shows the name, platform and dates of a device this machine knows", () => {
    const addedAtMs = Date.UTC(2026, 8, 20, 12, 0, 0);
    const known = device("local", "active", true, null, {
      name: "CANER-PC",
      platform: "windows",
      addedAtMs,
      lastActiveAtMs: Date.UTC(2026, 8, 30, 9, 30, 0),
    });
    const html = render([known, REMOTE], "local");
    expect(factLabels(html)).toEqual(["Status", "Name", "Platform", "Added", "Last active"]);
    const { visible, technical } = splitText(html);
    expect(visible).toContain("CANER-PC");
    expect(visible).toContain("Windows");
    expect(visible).toContain(formatDateTime(addedAtMs, "en-US"));
    // The device in use is active now, so it says so instead of a reading of the clock.
    expect(visible).toContain("Now");
    expect(technical).not.toContain("CANER-PC");
  });

  it("dates another device by what was recorded, and shows no row for what is not known", () => {
    const addedAtMs = Date.UTC(2026, 8, 28, 8, 15, 0);
    const lastActiveAtMs = Date.UTC(2026, 8, 29, 22, 5, 0);
    const recorded = device("remote", "active", false, null, { addedAtMs, lastActiveAtMs });
    const html = render([LOCAL, recorded], "remote");
    expect(factLabels(html)).toEqual(["Status", "Added", "Last active"]);
    const { visible } = splitText(html);
    expect(visible).toContain(formatDateTime(addedAtMs, "en-US"));
    expect(visible).toContain(formatDateTime(lastActiveAtMs, "en-US"));
    expect(visible).not.toContain("Now");

    expect(factLabels(render([LOCAL, REMOTE], "remote"))).toEqual(["Status"]);
  });

  it("names a platform the way its makers do, and leaves an unlisted one as it came", () => {
    const shown = (platform: string): string =>
      splitText(render([device("local", "active", true, null, { platform })], "local")).visible;
    expect(shown("macos")).toContain("macOS");
    expect(shown("linux")).toContain("Linux");
    expect(shown("ios")).toContain("iOS");
    expect(shown("freebsd")).toContain("freebsd");
  });

  it("names a device with a long id by the start of that id", () => {
    const longId = "ed5c016a3f8b9c2d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5";
    const html = render([LOCAL, device(longId, "active", false)], longId);
    expect(byRole(html, "heading", "Device ed5c016")).not.toBeNull();
    // The whole id is still there, in Technical details, for copying.
    expect(splitText(html).technical).toContain(longId);
  });

  it("marks the device in use as This device", () => {
    const { visible } = splitText(render([LOCAL, REMOTE], "local"));
    expect(visible).toContain("Device local");
    expect(visible).toContain("This device");
  });

  it("folds the ids and the key version into collapsed Technical details", () => {
    const html = render([LOCAL, REMOTE], "remote");
    expect(isExpanded(html, "Technical details")).toBe(false);
    const { technical, visible } = splitText(html);
    for (const label of ["Device id", "Endpoint id", "Key version", "Current manifest id"]) {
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
      "Revoking signs this device out of your account. It can no longer read new messages or act for you.",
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
    expect(noAdmin).toContain("To revoke devices, first enable administration on this device.");
  });

  it("shows a plain not-found state once the device leaves the account snapshot", () => {
    const html = render([LOCAL], "remote");
    expect(html).toContain("Device not found");
    expect(html).toContain("This device is no longer in your account&#x27;s device list.");
    expect(byRole(html, "button", "Revoke device")).toBeNull();
    expect(byRole(html, "button", "Close device details")).not.toBeNull();
  });

  it("shows the same rows in Turkish", () => {
    const known = device("local", "active", true, null, {
      name: "CANER-PC",
      platform: "windows",
      addedAtMs: 1_000,
      lastActiveAtMs: 2_000,
    });
    const html = render([known, REMOTE], "local", { locale: "tr" });
    expect(factLabels(html)).toEqual(["Durum", "Ad", "Platform", "Eklenme", "Son etkinlik"]);
    const { visible } = splitText(html);
    expect(visible).toContain("Windows");
    expect(visible).toContain("\u{15e}imdi");
  });

  it("speaks plain Turkish, with no generation or projection words", () => {
    const html = render([LOCAL, REMOTE], "remote", { locale: "tr" });
    expect(html).toContain("remote cihaz\u0131");
    expect(html).toContain("Durum");
    expect(html).toContain("Teknik ayr\u0131nt\u0131lar");
    expect(html).toContain("Anahtar s\u00fcr\u00fcm\u00fc");
    expect(byRole(html, "button", "Cihaz\u0131 kald\u0131r")).not.toBeNull();
    expect(html).toContain("oturumunu kapat\u0131r");
    expect(textContent(parseMarkup(html))).not.toMatch(/nesil|projeksiyon|yetki/i);
  });
});
