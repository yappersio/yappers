import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { StorageCompactionStatus } from "../../bridge/storageCompactionBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { StorageCompactionView } from "./StorageCompactionGroup";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));

const STATUS: StorageCompactionStatus = {
  fileBytes: 734_003_200,
  requested: false,
  lastOutcome: "compacted",
  lastCompactedAtMs: 1_800_000_000_000,
};

afterEach(() => {
  vi.unstubAllGlobals();
});

function render({
  status = STATUS,
  errorCode = null,
  locale = "en",
}: {
  status?: StorageCompactionStatus | null;
  errorCode?: string | null;
  locale?: "en" | "tr";
} = {}): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <StorageCompactionView
        status={status}
        errorCode={errorCode}
        busy={false}
        onRequest={() => undefined}
        onRetry={() => undefined}
        onRestart={() => undefined}
      />
    </I18nProvider>,
  );
}

describe("the storage group", () => {
  it("shows the store size and the last result once, with the request", () => {
    const html = render();
    expect(html).toContain("700 MB");
    expect(html).toContain("Compacted");
    expect(byRole(html, "button", "Free up space")).not.toBeNull();
  });

  it("names a result that needed no cleanup", () => {
    const html = render({ status: { ...STATUS, lastOutcome: "not_worth", lastCompactedAtMs: null } });
    expect(html).toContain("No cleanup needed");
  });

  it("offers Restart now on the desktop once the request is saved", () => {
    const html = render({ status: { ...STATUS, requested: true } });
    expect(html).toContain("The cleanup runs the next time Yappers starts.");
    expect(byRole(html, "button", "Restart now")).not.toBeNull();
    expect(byRole(html, "button", "Free up space")).toBeNull();
  });

  it("says the next start runs it on a phone, without a restart", () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Linux; Android 14)" });
    const html = render({ status: { ...STATUS, requested: true } });
    expect(html).toContain("The cleanup runs the next time Yappers starts.");
    expect(byRole(html, "button", "Restart now")).toBeNull();
    const requested = byRole(html, "button", "Requested");
    expect(requested).not.toBeNull();
    expect(requested?.attrs["aria-disabled"]).toBe("true");
  });

  it("shows a refusal's copy and a retry before any status is read", () => {
    const html = render({ status: null, errorCode: "app_locked" });
    expect(html).toContain("Yappers is locked.");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
  });

  it("keeps the request disabled while the first read runs", () => {
    const html = render({ status: null });
    const request = byRole(html, "button", "Free up space");
    expect(request).not.toBeNull();
    expect(request?.attrs["aria-disabled"]).toBe("true");
  });

  it("speaks Turkish", () => {
    const html = render({ locale: "tr", status: { ...STATUS, requested: true } });
    expect(html).toContain("Depolama");
    expect(html).toContain("Şimdi yeniden başlat");
  });
});
