import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedVoiceMicTest } from "../../bridge/scopedVoiceBridge";
import { voiceMessages as en } from "../../i18n/catalogs/en/voice";
import { voiceMessages as tr } from "../../i18n/catalogs/tr/voice";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, isChecked, parseMarkup, textContent } from "../../test/markup";

import {
  micTestStatusLine,
  ScopedVoiceMicLevel,
  ScopedVoiceMicTestControls,
} from "./ScopedVoiceMicTestPanel";
import { MIC_TEST_OFF } from "./scopedVoiceMicTestStore";

const listening: ScopedVoiceMicTest = {
  active: true,
  hearing: false,
  source: "device",
  error: null,
};
const inCall: ScopedVoiceMicTest = { active: true, hearing: false, source: "call", error: null };

type Controls = Parameters<typeof ScopedVoiceMicTestControls>[0];

/** The words a reader gets from `html`, its entities decoded. */
const wordsOf = (html: string) => textContent(parseMarkup(html));

function render(overrides: Partial<Controls> = {}, locale: "en" | "tr" = "en") {
  const props: Controls = {
    meter: <span data-testid="meter" />,
    status: listening,
    pending: false,
    errorCode: null,
    sensitivity: 0,
    sensitivityErrorCode: null,
    sensitivityReady: true,
    muted: false,
    onSensitivityChange: () => {},
    onSensitivityCommit: () => {},
    onHearingChange: () => {},
    onRetry: () => {},
    ...overrides,
  };
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedVoiceMicTestControls {...props} />
    </I18nProvider>,
  );
}

describe("micTestStatusLine", () => {
  it("says how the test stands, in words", () => {
    expect(micTestStatusLine(listening, false, false, en)).toBe(en.micTestListening);
    expect(micTestStatusLine(MIC_TEST_OFF, true, false, en)).toBe(en.micTestStarting);
    expect(micTestStatusLine(inCall, false, false, en)).toBe(en.micTestInCall);
    expect(micTestStatusLine(inCall, false, true, en)).toBe(en.micTestMuted);
    expect(micTestStatusLine(listening, false, false, tr)).toBe(tr.micTestListening);
  });

  it("says nothing before the test is asked for, and nothing beside the error's own callout", () => {
    expect(micTestStatusLine(MIC_TEST_OFF, false, false, en)).toBeNull();
    expect(micTestStatusLine({ ...listening, error: "device_busy" }, false, false, en)).toBeNull();
  });

  it("does not take a device mute for a reason when the test runs on its own devices", () => {
    expect(micTestStatusLine(listening, false, true, en)).toBe(en.micTestListening);
  });
});

describe("ScopedVoiceMicTestControls", () => {
  it("shows the meter with its label, and what it shows in words", () => {
    const html = render();
    expect(html).toContain('data-testid="meter"');
    expect(html).toContain("Input level");
    const status = byRole(html, "status");
    expect(status).not.toBeNull();
    expect(wordsOf(html)).toContain(en.micTestListening);
  });

  it("has the sensitivity slider, named and valued, with what it does written under it", () => {
    const off = byRole(render(), "slider", "Input sensitivity");
    expect(off?.attrs["aria-valuenow"]).toBe("0");
    expect(off?.attrs["aria-valuemin"]).toBe("0");
    expect(off?.attrs["aria-valuemax"]).toBe("100");
    expect(off?.attrs["aria-valuetext"]).toBe("Off");
    expect(wordsOf(render())).toContain(en.inputSensitivityHint);

    const set = byRole(render({ sensitivity: 35 }), "slider", "Input sensitivity");
    expect(set?.attrs["aria-valuenow"]).toBe("35");
    expect(set?.attrs["aria-valuetext"]).toBe("35%");
  });

  it("holds the slider until the voice settings are read", () => {
    const waiting = byRole(render({ sensitivityReady: false }), "slider", "Input sensitivity");
    expect(waiting?.attrs["aria-disabled"]).toBe("true");
    const ready = byRole(render(), "slider", "Input sensitivity");
    expect(ready?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("offers Hear myself while the test's own devices run", () => {
    const html = render();
    const hear = byRole(html, "switch", "Hear myself");
    expect(hear).not.toBeNull();
    expect(hear !== null && "disabled" in hear.attrs).toBe(false);
    expect(isChecked(html, "Hear myself")).toBe(false);
    expect(wordsOf(html)).toContain(en.hearMyselfHint);
    expect(isChecked(render({ status: { ...listening, hearing: true } }), "Hear myself")).toBe(true);
  });

  it("takes Hear myself away in a call, and says why", () => {
    const html = render({ status: inCall });
    const hear = byRole(html, "switch", "Hear myself");
    expect(hear !== null && "disabled" in hear.attrs).toBe(true);
    expect(wordsOf(html)).toContain(en.hearMyselfInCall);
    expect(wordsOf(html)).not.toContain(en.hearMyselfHint);
    expect(wordsOf(html)).toContain(en.micTestInCall);
  });

  it("says a muted call keeps the meter still", () => {
    const html = render({ status: inCall, muted: true });
    expect(wordsOf(html)).toContain(en.micTestMuted);
    expect(wordsOf(html)).not.toContain(en.micTestInCall);
  });

  it("takes Hear myself away before the test runs, and while its devices fail", () => {
    const off = byRole(render({ status: MIC_TEST_OFF, pending: true }), "switch", "Hear myself");
    expect(off !== null && "disabled" in off.attrs).toBe(true);
    const failing = render({ status: { ...listening, error: "device_busy" } });
    const hear = byRole(failing, "switch", "Hear myself");
    expect(hear !== null && "disabled" in hear.attrs).toBe(true);
  });

  it("says devices that do not open cannot run the test, why, and offers Try again", () => {
    const html = render({ status: { ...listening, error: "permission_denied" } });
    expect(wordsOf(html)).toContain(en.micTestFailed);
    expect(wordsOf(html)).toContain(en.mediaError("permission_denied"));
    expect(byRole(html, "button", "Try again")).not.toBeNull();
    expect(hasPart(html, "voice-mic-test", "status")).toBe(false);
  });

  it("shows no callout while the devices run", () => {
    expect(wordsOf(render())).not.toContain(en.micTestFailed);
    expect(byRole(render(), "button", "Try again")).toBeNull();
  });

  it("shows a refused command and a refused sensitivity, each as an alert", () => {
    const quiet = render();
    expect(byRole(quiet, "alert")).toBeNull();
    const refused = render({ errorCode: "scoped_storage_unavailable" });
    expect(byRole(refused, "alert")).not.toBeNull();
    const both = render({
      errorCode: "scoped_storage_unavailable",
      sensitivityErrorCode: "scoped_rejected",
    });
    expect(both.match(/role="alert"/g)).toHaveLength(2);
  });

  it("is written in Turkish when the app is", () => {
    const html = render({ sensitivity: 35 }, "tr");
    expect(html).toContain("Giri\u015f d\u00fczeyi");
    const slider = byRole(html, "slider", "Giri\u015f duyarl\u0131l\u0131\u011f\u0131");
    expect(slider?.attrs["aria-valuetext"]).toBe("%35");
    expect(byRole(html, "switch", "Kendimi duy")).not.toBeNull();
    expect(wordsOf(html)).toContain(tr.micTestListening);
    const off = byRole(render({}, "tr"), "slider", "Giri\u015f duyarl\u0131l\u0131\u011f\u0131");
    expect(off?.attrs["aria-valuetext"]).toBe("Kapal\u0131");
  });
});

describe("ScopedVoiceMicLevel", () => {
  function level(sensitivity: number, locale: "en" | "tr" = "en") {
    return renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <ScopedVoiceMicLevel sensitivity={sensitivity} />
      </I18nProvider>,
    );
  }

  it("is a meter named for the input level, still while nothing is heard", () => {
    const html = level(40);
    const meter = byRole(html, "meter", "Input level");
    expect(meter?.attrs["aria-valuenow"]).toBe("0");
    expect(meter?.attrs["aria-valuemin"]).toBe("0");
    expect(meter?.attrs["aria-valuemax"]).toBe("100");
    expect(byRole(level(40, "tr"), "meter", "Giri\u015f d\u00fczeyi")).not.toBeNull();
  });

  it("draws the gate's threshold across it where the sensitivity is, and draws it quiet", () => {
    const html = level(40);
    expect(hasPart(html, "meter", "threshold")).toBe(true);
    expect(html).toMatch(/data-part="threshold"[^>]*style="--t:0\.4"/);
    expect(html).toContain('data-passing="false"');
  });

  it("draws no line when the sensitivity is off: everything is sent", () => {
    const html = level(0);
    expect(hasPart(html, "meter", "threshold")).toBe(false);
  });
});
