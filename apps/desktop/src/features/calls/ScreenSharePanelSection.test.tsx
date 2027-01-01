import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { screenShareMessages as screenShareEn } from "../../i18n/catalogs/en/screenShare";
import { screenShareMessages as screenShareTr } from "../../i18n/catalogs/tr/screenShare";
import { byRole, hasPart } from "../../test/markup";

import { ScreenSharePanelView } from "./ScreenSharePanelSection";

type Props = Parameters<typeof ScreenSharePanelView>[0];

function render(props: Partial<Props> = {}, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScreenSharePanelView
        canCapture
        canShare
        sharing={false}
        starting={false}
        watchedName={null}
        live={<section data-scope="share-live" data-part="root" />}
        dialog={<div data-scope="go-live" data-part="dialog-slot" />}
        onShare={() => {}}
        onOpenStage={() => {}}
        onStopWatching={() => {}}
        {...props}
      />
    </I18nProvider>,
  );
}

describe("ScreenSharePanelView", () => {
  it("has no copy for a screen share that stops the camera: both run together", () => {
    expect("cameraStoppedForScreen" in screenShareEn).toBe(false);
    expect("cameraStoppedForScreen" in screenShareTr).toBe(false);
  });

  it("offers Share screen where this device can capture", () => {
    const html = render();
    const button = byRole(html, "button", "Share screen");
    expect(button).not.toBeNull();
    expect(button?.attrs["aria-disabled"]).toBeUndefined();
    expect(button?.attrs["aria-busy"]).toBeUndefined();
    expect(hasPart(html, "go-live", "dialog-slot")).toBe(true);
    expect(hasPart(html, "share-live", "root")).toBe(false);
  });

  it("is not there at all where the device cannot capture and nothing is going", () => {
    expect(render({ canCapture: false })).toBe("");
  });

  it("waits for the call to connect: the button is held until then", () => {
    const button = byRole(render({ canShare: false }), "button", "Share screen");
    expect(button?.attrs["aria-disabled"]).toBe("true");
  });

  it("shows the button busy while the picker is open or the share starts, so a second click is nothing", () => {
    const button = byRole(render({ starting: true }), "button", "Share screen");
    expect(button?.attrs["aria-busy"]).toBe("true");
    expect(button?.attrs["aria-disabled"]).toBe("true");
  });

  it("puts the live section in the button's place while this device shares", () => {
    const html = render({ sharing: true });
    expect(hasPart(html, "share-live", "root")).toBe(true);
    expect(byRole(html, "button", "Share screen")).toBeNull();
  });

  it("keeps a share that started stoppable however the capability moved", () => {
    const html = render({ canCapture: false, sharing: true });
    expect(hasPart(html, "share-live", "root")).toBe(true);
    expect(hasPart(html, "share-panel", "root")).toBe(true);
  });

  it("names the stream this device watches, with the way to open it and to stop", () => {
    const html = render({ watchedName: "Aiko Tanaka" });
    expect(hasPart(html, "share-watching", "root")).toBe(true);
    expect(html).toContain("Watching Aiko Tanaka");
    const open = byRole(html, "button", "Open the stream: Aiko Tanaka");
    expect(open).not.toBeNull();
    expect("disabled" in (open?.attrs ?? {})).toBe(false);
    expect(byRole(html, "button", "Stop watching Aiko Tanaka's screen")).not.toBeNull();
  });

  it("names the stream on a device that cannot share, and shows no Share screen", () => {
    const html = render({ canCapture: false, watchedName: "Aiko Tanaka" });
    expect(hasPart(html, "share-watching", "root")).toBe(true);
    expect(byRole(html, "button", "Share screen")).toBeNull();
  });

  it("cannot open a stage that is not there", () => {
    const open = byRole(
      render({ watchedName: "Aiko Tanaka", onOpenStage: undefined }),
      "button",
      "Open the stream: Aiko Tanaka",
    );
    expect("disabled" in (open?.attrs ?? {})).toBe(true);
  });

  it("is written in Turkish when the app is", () => {
    const html = render({ watchedName: "Aiko Tanaka" }, "tr");
    expect(byRole(html, "button", "Ekran\u0131 payla\u015f")).not.toBeNull();
    expect(html).toContain("Aiko Tanaka izleniyor");
  });
});

it("reads both share controls from the screen publisher even during a camera call", async () => {
  const { readFileSync } = await vi.importActual<{
    readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
  const source = readFileSync(new URL("./ScreenSharePanelSection.tsx", import.meta.url), "utf8");
  expect(source).not.toContain("cameraOn()");
  expect(source.match(/share.phase === "live"/g)).toHaveLength(2);
});
