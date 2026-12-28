import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../i18n/I18nProvider";
import { byRole } from "../test/markup";

const native = vi.hoisted(() => ({ request: vi.fn() }));
vi.mock("../shared/platform/androidNative", () => ({ requestAndroidNative: native.request }));

import {
  openFullScreenIntentSettings,
  refreshNativeNotificationStatus,
  type AndroidNotificationStatus,
} from "./androidNotifications";
import { FullScreenIntentOffer, fullScreenIntentOfferVisible } from "./FullScreenIntentOffer";

function status(fullScreenIntentAllowed?: boolean): AndroidNotificationStatus {
  return {
    permissionGranted: true,
    enabled: true,
    audibleChannelEnabled: true,
    silentChannelEnabled: true,
    canRequest: false,
    ...(fullScreenIntentAllowed === undefined ? {} : { fullScreenIntentAllowed }),
  };
}

function render(node: ReactElement, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>{node}</I18nProvider>,
  );
}

beforeEach(() => {
  native.request.mockReset();
  native.request.mockResolvedValue(undefined);
});
afterEach(() => vi.unstubAllGlobals());

describe("the full-screen call permission offer", () => {
  it("is shown on Android while the permission is missing", () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Linux; Android 14)" });
    const html = render(<FullScreenIntentOffer status={status(false)} />);
    expect(html).toContain("Lets calls show on the locked screen");
    expect(byRole(html, "button", "Open settings")).not.toBeNull();
    expect(fullScreenIntentOfferVisible(status(false))).toBe(true);
  });

  it("is skipped once granted or while the status is not known yet", () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Linux; Android 15)" });
    expect(render(<FullScreenIntentOffer status={status(true)} />)).toBe("");
    expect(render(<FullScreenIntentOffer status={status()} />)).toBe("");
    expect(render(<FullScreenIntentOffer status={null} />)).toBe("");
    expect(fullScreenIntentOfferVisible(status(true))).toBe(false);
  });

  it("never opens the system page by itself, so a person can skip it", async () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Linux; Android 14)" });
    render(<FullScreenIntentOffer status={status(false)} />);
    expect(native.request).not.toHaveBeenCalled();
    await openFullScreenIntentSettings();
    expect(native.request).toHaveBeenCalledExactlyOnceWith("notifications.fullScreenSettings");
  });

  it("never appears on iPhone or desktop, even when the flag is false", () => {
    vi.stubGlobal("navigator", { userAgent: "iPhone" });
    expect(render(<FullScreenIntentOffer status={status(false)} />)).toBe("");
    expect(fullScreenIntentOfferVisible(status(false))).toBe(false);
    vi.stubGlobal("navigator", { userAgent: "Windows NT 10.0" });
    expect(render(<FullScreenIntentOffer status={status(false)} />)).toBe("");
    expect(fullScreenIntentOfferVisible(status(false))).toBe(false);
  });

  it("reads the Android status flag and speaks Turkish", async () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Linux; Android 14)" });
    native.request.mockResolvedValueOnce(status(false));
    expect((await refreshNativeNotificationStatus()).fullScreenIntentAllowed).toBe(false);
    expect(render(<FullScreenIntentOffer status={status(false)} />, "tr"))
      .toContain("Aramaların kilit ekranında görünmesini sağlar");
    expect(render(<FullScreenIntentOffer status={status(false)} />, "tr")).toContain("Ayarları aç");
  });
});
