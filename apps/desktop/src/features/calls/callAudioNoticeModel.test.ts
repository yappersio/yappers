import { describe, expect, it } from "vitest";

import { deCatalog } from "../../i18n/catalogs/de";
import { enCatalog } from "../../i18n/catalogs/en";
import { esCatalog } from "../../i18n/catalogs/es";
import { frCatalog } from "../../i18n/catalogs/fr";
import { ptBrCatalog } from "../../i18n/catalogs/pt-BR";
import { trCatalog } from "../../i18n/catalogs/tr";
import {
  type CallAudioProblem,
  callAudioNoticeState,
  callAudioNoticeText,
} from "./callAudioNoticeModel";

describe("the call's audio notice", () => {
  it("shows nothing while the devices run, or a default stands in for a missing one", () => {
    expect(callAudioNoticeState({ mediaError: null, deviceState: "ready" }, true)).toBeNull();
    expect(callAudioNoticeState({ mediaError: null, deviceState: "fallback" }, true)).toBeNull();
    expect(callAudioNoticeState({ mediaError: null, deviceState: null }, true)).toBeNull();
  });

  it("says why the devices do not open, and that they are tried again meanwhile", () => {
    const cases: [string, CallAudioProblem][] = [
      ["device_busy", "busy"],
      ["device_unavailable", "not_found"],
      ["unsupported_format", "format"],
      ["audio_failed", "unknown"],
    ];
    for (const [mediaError, problem] of cases) {
      expect(callAudioNoticeState({ mediaError, deviceState: "lost" }, true)).toEqual({
        problem, retrying: true, actions: ["retry", "devices"],
      });
    }
  });

  it("is not retrying once the backend gave the devices up", () => {
    // A voice channel left without media (devices that never opened on a phone).
    expect(callAudioNoticeState({ mediaError: "device_busy", deviceState: null }, true))
      .toEqual({ problem: "busy", retrying: false, actions: ["retry", "devices"] });
  });

  it("sends a refused microphone to the system's privacy page where one can be opened", () => {
    expect(callAudioNoticeState({ mediaError: "permission_denied", deviceState: "lost" }, true))
      .toEqual({ problem: "permission", retrying: true, actions: ["retry", "system_settings"] });
    expect(callAudioNoticeState({ mediaError: "permission_denied", deviceState: "lost" }, false))
      .toEqual({ problem: "permission", retrying: true, actions: ["retry", "devices"] });
  });

  it("tells a call without a microphone that it is heard but cannot be heard", () => {
    expect(callAudioNoticeState({ mediaError: null, deviceState: "no_microphone" }, true))
      .toEqual({ problem: "no_microphone", retrying: false, actions: ["retry", "devices"] });
  });

  it("offers nothing to try where voice is unsupported", () => {
    expect(callAudioNoticeState({ mediaError: "unsupported", deviceState: null }, true))
      .toEqual({ problem: "unsupported", retrying: false, actions: [] });
  });

  it("leaves a media error that is not the devices' to the voice panel", () => {
    expect(callAudioNoticeState({ mediaError: "session_busy", deviceState: null }, true))
      .toBeNull();
    expect(callAudioNoticeState({ mediaError: "media_ended", deviceState: null }, true))
      .toBeNull();
  });

  it("has short copy for every problem in all six languages", () => {
    const problems: CallAudioProblem[] = ["busy", "not_found", "permission", "format", "unknown",
      "unsupported", "no_microphone"];
    for (const catalog of [enCatalog, trCatalog, deCatalog, esCatalog, frCatalog, ptBrCatalog]) {
      const said = problems.map(problem => callAudioNoticeText(catalog.calls, problem));
      expect(new Set(said).size).toBe(problems.length);
      for (const line of said) {
        expect(line.length).toBeGreaterThan(10);
        expect(line.length).toBeLessThan(120);
      }
      for (const label of [catalog.calls.audioTryAgain, catalog.calls.audioSettings,
        catalog.calls.audioRetrying]) expect(label.length).toBeGreaterThan(2);
    }
    expect(callAudioNoticeText(enCatalog.calls, "no_microphone"))
      .toBe("You can hear others, but they can't hear you. No microphone found.");
  });
});
