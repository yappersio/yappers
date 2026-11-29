import { expect, it, vi } from "vitest";

import {
  APP_PICKER_ENTER_DELAY_MS,
  APP_PICKER_EXIT_MS,
  appPickerPhaseStep,
  effectiveAppPickerPhase,
  initialAppPickerPhase,
  reducedMotionEnabled,
  resizeDurationMs,
} from "./scopedCreateChannelMotion";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const OVERLAYS = readFileSync(new URL("../../styles/components/overlays.css", import.meta.url), "utf8");
const CREATE_FORMS = readFileSync(new URL("../../styles/features/create-forms.css", import.meta.url), "utf8");

it("opens straight into the wide layout when the dialog starts on App room", () => {
  expect(initialAppPickerPhase("app", true)).toBe("visible");
  expect(initialAppPickerPhase("text", true)).toBe("gone");
  expect(initialAppPickerPhase("app", false)).toBe("gone");
});

it("lets the size start before the picker enters, and fades it out before collapsing", () => {
  expect(appPickerPhaseStep("gone", "app", true, false)).toEqual({
    phase: "entering",
    delayMs: APP_PICKER_ENTER_DELAY_MS,
  });
  expect(appPickerPhaseStep("entering", "app", true, false).phase).toBe("entering");
  expect(appPickerPhaseStep("visible", "app", true, false)).toEqual({ phase: "visible", delayMs: 0 });
  expect(appPickerPhaseStep("visible", "text", true, false)).toEqual({
    phase: "leaving",
    delayMs: APP_PICKER_EXIT_MS,
  });
  expect(appPickerPhaseStep("leaving", "text", true, false).phase).toBe("leaving");
  expect(appPickerPhaseStep("gone", "text", true, false)).toEqual({ phase: "gone", delayMs: 0 });
});

it("switches instantly under reduced motion", () => {
  expect(reducedMotionEnabled("reduced", false)).toBe(true);
  expect(reducedMotionEnabled("full", true)).toBe(true);
  expect(reducedMotionEnabled("full", false)).toBe(false);
  expect(appPickerPhaseStep("gone", "app", true, true)).toEqual({ phase: "visible", delayMs: 0 });
  expect(appPickerPhaseStep("visible", "text", true, true)).toEqual({ phase: "gone", delayMs: 0 });
  expect(effectiveAppPickerPhase("leaving", "text", true, true)).toBe("gone");
  expect(effectiveAppPickerPhase("leaving", "text", true, false)).toBe("leaving");
});

it("takes the look's own mid-duration, inside 180-240 ms", () => {
  expect(resizeDurationMs("140ms", "220ms")).toBe(180);
  expect(resizeDurationMs("180ms", "260ms")).toBe(220);
  expect(resizeDurationMs("0.18s", "0.26s")).toBe(220);
  expect(resizeDurationMs("", "")).toBe(200);
});

it("lets the picker fade before the fields collapse, and keeps reduced motion instant", () => {
  expect(CREATE_FORMS).toMatch(
    /\.hub-scope-create-channel\.hub-part-app\[data-state="leaving"\][^}]*opacity:\s*0/s,
  );
  expect(CREATE_FORMS).toContain(":root[data-hub-motion=\"reduced\"] .hub-scope-create-channel.hub-part-app");
  expect(CREATE_FORMS).toContain("@media (prefers-reduced-motion: reduce)");
  expect(OVERLAYS).toMatch(
    /\.hub-scope-dialog\.hub-part-content\[data-create-channel\][^}]*transition:[^;]*width var\(--hub-create-resize\)/s,
  );
  expect(OVERLAYS).toMatch(
    /:root\[data-hub-motion="reduced"\] \.hub-scope-dialog\.hub-part-content\[data-create-channel\][^}]*transition:\s*none/s,
  );
});
