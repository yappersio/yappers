import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import {
  byRole,
  countRole,
  describedBy,
  isChecked,
  parseMarkup,
  textContent,
} from "../../test/markup";

import type { PresetCapability, ScreenShareCapabilities } from "./capabilityProbe";
import { GoLiveDialogView, type GoLiveChoiceState } from "./GoLiveDialog";
import type { VideoInput } from "../calls/videoDevices";
import { offeredPresets } from "./goLiveModel";
import type { EncoderChoice } from "./screenSharePresets";

const H264: EncoderChoice = {
  codec: "h264_annexb",
  codecString: "avc1.640028",
  hardwareAcceleration: "prefer-hardware",
};

const SIZES = {
  p720: [1_280, 720, 1_500_000, 900_000],
  p1080: [1_920, 1_080, 2_500_000, 1_500_000],
  p1440: [2_560, 1_440, 4_000_000, 2_400_000],
  source: [2_560, 1_440, 4_000_000, 2_400_000],
} as const;

/** Every preset the host lists; `directViewers` is what the host estimated for each. */
function capabilities(
  encoderOf: (preset: PresetCapability) => EncoderChoice | null = () => H264,
  directViewers = 4,
): ScreenShareCapabilities {
  const presets = (Object.keys(SIZES) as Array<keyof typeof SIZES>).flatMap((resolution) =>
    ([15, 30, 60] as const).map((frameRate) => {
      const [maxWidth, maxHeight, targetBps, sharpTextBps] = SIZES[resolution];
      const preset: PresetCapability = {
        resolution,
        frameRate,
        maxWidth,
        maxHeight,
        targetBps,
        sharpTextBps,
        directViewers,
        encoder: null,
      };
      return { ...preset, encoder: encoderOf(preset) };
    }),
  );
  return { canCapture: true, native: false, presets, decoders: ["h264_annexb", "vp8"], h264Level: 51, cameraPreset: null };
}

const CHOICE: GoLiveChoiceState = {
  surface: "monitor",
  deviceId: null,
  quality: { resolution: "p1080", frameRate: 30, bestFor: "motion" },
  bestFor: "motion",
  sound: true,
};

function render({
  caps = capabilities(),
  choice = CHOICE,
  privacyMode = false,
  soundAvailable = false,
  loading = false,
  working = false,
  denied = false,
  open = true,
  locale = "en",
  offersDevice = false,
  offersScreen = true,
  devices = null,
}: {
  caps?: ScreenShareCapabilities;
  choice?: GoLiveChoiceState;
  privacyMode?: boolean;
  soundAvailable?: boolean;
  loading?: boolean;
  working?: boolean;
  denied?: boolean;
  open?: boolean;
  locale?: "en" | "tr";
  offersDevice?: boolean;
  offersScreen?: boolean;
  devices?: VideoInput[] | null;
} = {}): string {
  return inLocale(
    locale,
    <GoLiveDialogView
      open={open}
      portal={false}
      description="Share your screen with everyone in Lounge."
      choice={choice}
      offered={loading ? [] : offeredPresets(caps, privacyMode)}
      privacyMode={privacyMode}
      soundAvailable={soundAvailable}
      offersDevice={offersDevice}
      offersScreen={offersScreen}
      devices={devices}
      loading={loading}
      working={working}
      denied={denied}
      onOpenSettings={() => {}}
      onChange={() => {}}
      onSubmit={() => ({ ok: true })}
      onClose={() => {}}
    />,
  );
}

function inLocale(locale: "en" | "tr", node: ReactNode): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {node}
    </I18nProvider>,
  );
}

function words(html: string): string {
  return textContent(parseMarkup(html));
}

describe("GoLiveDialogView", () => {
  it("says where macOS allows the capture it refused, with a button there", () => {
    const html = render({ denied: true });
    const alert = byRole(html, "alert");
    expect(alert?.attrs["data-part"]).toBe("denied");
    expect(words(html)).toContain("Allow Yappers in System Settings > Privacy > Screen Recording.");
    expect(byRole(html, "button", "Open Settings")).not.toBeNull();
    const tr = render({ denied: true, locale: "tr" });
    expect(words(tr)).toContain("Sistem Ayarları > Gizlilik > Ekran Kaydı'nda Yappers'a izin ver.");
    expect(byRole(tr, "button", "Ayarları aç")).not.toBeNull();
    expect(byRole(render(), "button", "Open Settings")).toBeNull();
  });

  it("is a Yappers dialog named Go live that renders nothing while closed", () => {
    expect(byRole(render(), "dialog", "Go live")).not.toBeNull();
    expect(byRole(render({ open: false }), "dialog")).toBeNull();
  });

  it("offers Screen and Window as two cards, the chosen kind selected", () => {
    const html = render();
    expect(byRole(html, "radio", "Screen")).not.toBeNull();
    expect(byRole(html, "radio", "Window")).not.toBeNull();
    expect(isChecked(html, "Screen")).toBe(true);
    expect(isChecked(html, "Window")).toBe(false);
    const window = render({ choice: { ...CHOICE, surface: "window" } });
    expect(isChecked(window, "Window")).toBe(true);
    expect(isChecked(window, "Screen")).toBe(false);
  });

  it("says which picker comes next, for the chosen kind", () => {
    expect(words(render())).toContain("Next, your system asks which screen to share.");
    expect(words(render({ choice: { ...CHOICE, surface: "window" } }))).toContain(
      "Next, your system asks which window to share.",
    );
  });

  it("puts the covered-or-minimized window tip on the Window choice only, in both languages", () => {
    const screen = render();
    expect(byRole(screen, "button", "Sharing a window")).toBeNull();

    const window = render({ choice: { ...CHOICE, surface: "window" } });
    expect(byRole(window, "button", "Sharing a window")).not.toBeNull();
    // The tip sits outside the card's label, so the radio keeps its own name.
    expect(byRole(window, "radio", "Window")).not.toBeNull();
    expect(words(window)).toContain("Sharing a window");
    // The note opens from the (?) and is not inline copy in the dialog.
    expect(words(window)).not.toContain("A window that is covered or minimized");

    const turkish = render({ choice: { ...CHOICE, surface: "window" }, locale: "tr" });
    expect(byRole(turkish, "button", "Pencere payla\u015f\u0131m\u0131")).not.toBeNull();
    expect(byRole(turkish, "radio", "Pencere")).not.toBeNull();
  });

  it("offers every resolution and frame rate the device can encode, the chosen ones selected", () => {
    const html = render();
    for (const name of ["720p", "1080p", "1440p", "Source", "15 fps", "30 fps", "60 fps"]) {
      expect(byRole(html, "radio", name), name).not.toBeNull();
    }
    expect(isChecked(html, "1080p")).toBe(true);
    expect(isChecked(html, "30 fps")).toBe(true);
    expect(isChecked(html, "720p")).toBe(false);
  });

  it("offers only the presets that have an encoder", () => {
    const noSixty = capabilities((preset) => (preset.frameRate === 60 ? null : H264));
    const html = render({ caps: noSixty });
    expect(byRole(html, "radio", "60 fps")).toBeNull();
    expect(byRole(html, "radio", "30 fps")).not.toBeNull();
    const noSource = capabilities((preset) => (preset.resolution === "source" ? null : H264));
    expect(byRole(render({ caps: noSource }), "radio", "Source")).toBeNull();
  });

  it("shows how many viewers the connection feeds directly at the chosen quality", () => {
    const text = words(render());
    expect(text).toContain("Your connection feeds about 4 viewers directly at this quality.");
    expect(text).toContain("Everyone past that watches through other viewers.");
    expect(words(render({ caps: capabilities(() => H264, 1) }))).toContain(
      "Your connection feeds 1 viewer directly at this quality.",
    );
    expect(words(render({ caps: capabilities(() => H264, 0) }))).toContain(
      "Your connection can't stream at this quality. Choose a lower one.",
    );
  });

  it("says who can watch, and has no Include sound where the host cannot capture it", () => {
    const html = render();
    expect(words(html)).toContain("Only people in this call can watch.");
    expect(html.toLowerCase()).not.toContain("sound");
    expect(html.toLowerCase()).not.toContain("audio");
    expect(countRole(html, "checkbox")).toBe(0);
    expect(countRole(html, "switch")).toBe(0);
  });

  it("offers Include sound where the host captures it, as the choice says", () => {
    const on = render({ soundAvailable: true });
    expect(byRole(on, "switch", "Include sound")).not.toBeNull();
    expect(isChecked(on, "Include sound")).toBe(true);
    expect(describedBy(on, "switch", "Include sound")).toBe(
      "All computer audio except Yappers",
    );
    const off = render({ soundAvailable: true, choice: { ...CHOICE, sound: false } });
    expect(isChecked(off, "Include sound")).toBe(false);
    // Held with the rest while the picker is open.
    const held = byRole(render({ soundAvailable: true, working: true }), "switch", "Include sound");
    expect("disabled" in (held?.attrs ?? {})).toBe(true);
    expect(byRole(render({ soundAvailable: true, locale: "tr" }), "switch", "Sesi de payla\u015f"))
      .not.toBeNull();
  });

  it("goes live with a button that is ready once the device has answered", () => {
    const ready = byRole(render(), "button", "Go live");
    expect(ready).not.toBeNull();
    expect(ready?.attrs["aria-disabled"]).toBeUndefined();
    const held = byRole(
      render({ loading: true, choice: { ...CHOICE, quality: null } }),
      "button",
      "Go live",
    );
    expect(held?.attrs["aria-disabled"]).toBe("true");
  });

  it("says the device is being read while it is, and shows no quality yet", () => {
    const html = render({ loading: true, choice: { ...CHOICE, quality: null } });
    expect(byRole(html, "status")?.attrs["data-part"]).toBe("loading");
    expect(words(html)).toContain("Checking what this device can share\u2026");
    expect(byRole(html, "radio", "1080p")).toBeNull();
  });

  it("says so when the device can encode nothing, and does not let it go live", () => {
    const html = render({ caps: capabilities(() => null), choice: { ...CHOICE, quality: null } });
    expect(byRole(html, "alert")?.attrs["data-part"]).toBe("empty");
    expect(words(html)).toContain("This device can't encode video for sharing.");
    expect(byRole(html, "button", "Go live")?.attrs["aria-disabled"]).toBe("true");
  });

  it("holds the choices while the source picker is open, and says it waits", () => {
    const html = render({ working: true });
    expect(words(html)).toContain("Waiting for your choice\u2026");
    expect("disabled" in (byRole(html, "radio", "Window")?.attrs ?? {})).toBe(true);
    expect("disabled" in (byRole(html, "radio", "720p")?.attrs ?? {})).toBe(true);
    expect("disabled" in (byRole(render(), "radio", "720p")?.attrs ?? {})).toBe(false);
  });

  it("offers Best for as one row, Smooth motion and Sharp text, in both languages", () => {
    const english = render();
    expect(byRole(english, "radio", "Smooth motion")).not.toBeNull();
    expect(byRole(english, "radio", "Sharp text")).not.toBeNull();
    expect(words(english)).toContain("Best for");

    const turkish = render({ locale: "tr" });
    expect(byRole(turkish, "radio", "Akıcı hareket")).not.toBeNull();
    expect(byRole(turkish, "radio", "Net yazı")).not.toBeNull();
    expect(words(turkish)).toContain("Şunun için");
  });

  it("in privacy mode offers 720p and 1080p at 30 fps at most, and says fewer viewers are fed directly", () => {
    const html = render({
      privacyMode: true,
      choice: { surface: "monitor", deviceId: null, quality: { resolution: "p720", frameRate: 30, bestFor: "motion" }, bestFor: "motion", sound: true },
    });
    expect(byRole(html, "radio", "720p")).not.toBeNull();
    expect(byRole(html, "radio", "1080p")).not.toBeNull();
    expect(byRole(html, "radio", "1440p")).toBeNull();
    expect(byRole(html, "radio", "Source")).toBeNull();
    expect(byRole(html, "radio", "60 fps")).toBeNull();
    expect(byRole(html, "radio", "30 fps")).not.toBeNull();
    expect(words(html)).toContain("Privacy mode: fewer viewers.");
    expect(words(html)).toContain("up to 1080p at 30 fps");
  });

  it("says nothing of privacy mode when it is off", () => {
    expect(words(render())).not.toContain("Privacy mode");
  });

  it("is written in Turkish when the app is", () => {
    const html = render({ locale: "tr" });
    expect(byRole(html, "dialog", "Yay\u0131na ba\u015fla")).not.toBeNull();
    expect(byRole(html, "radio", "Ekran")).not.toBeNull();
    expect(byRole(html, "radio", "Pencere")).not.toBeNull();
    expect(byRole(html, "button", "Yay\u0131na ba\u015fla")).not.toBeNull();
  });

  it("offers a video device as the third card only where this device streams one", () => {
    expect(byRole(render(), "radio", "Video device")).toBeNull();
    const html = render({ offersDevice: true });
    expect(byRole(html, "radio", "Video device")).not.toBeNull();
    expect(byRole(render({ offersDevice: true, locale: "tr" }), "radio", "Video cihazı")).not.toBeNull();
  });

  it("lists the devices with the chosen one shown, and its tip names OBS", () => {
    const html = render({
      offersDevice: true,
      choice: { ...CHOICE, surface: "device", deviceId: "obs" },
      devices: [
        { deviceId: "webcam", label: "Integrated Webcam" },
        { deviceId: "obs", label: "OBS Virtual Camera" },
      ],
    });
    expect(words(html)).toContain("OBS Virtual Camera");
    expect(words(html)).toContain("The stream starts with the device you chose.");
    // The (?) tip is named for what it explains; its text opens on hover or focus.
    expect(byRole(html, "button", "About video devices")).not.toBeNull();
  });

  it("holds Go live while no video device is listed, and says a refused camera is refused", () => {
    const none = render({
      offersDevice: true,
      choice: { ...CHOICE, surface: "device", deviceId: null },
      devices: [],
    });
    expect(byRole(none, "button", "Go live")?.attrs["aria-disabled"]).toBe("true");
    const denied = render({
      offersDevice: true,
      denied: true,
      choice: { ...CHOICE, surface: "device", deviceId: "obs" },
      devices: [{ deviceId: "obs", label: "OBS Virtual Camera" }],
    });
    expect(words(denied)).toContain("Allow camera access for Yappers in your system settings.");
  });

  it("offers only the video device where the screen is not captured (Linux)", () => {
    const html = render({
      offersDevice: true,
      offersScreen: false,
      choice: { ...CHOICE, surface: "device", deviceId: "obs" },
      devices: [{ deviceId: "obs", label: "OBS Virtual Camera" }],
    });
    expect(byRole(html, "radio", "Video device")).not.toBeNull();
    expect(byRole(html, "radio", "Screen")).toBeNull();
    expect(byRole(html, "radio", "Window")).toBeNull();
  });
});

