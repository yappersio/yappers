import { describe, expect, it } from "vitest";

import { parsePreviewUrl } from "./previewUrl";

describe("parsePreviewUrl", () => {
  it("defaults every field when the query string is empty", () => {
    expect(parsePreviewUrl("")).toEqual({
      scenario: null,
      route: null,
      look: null,
      locale: null,
      delayMs: null,
      liveClock: false,
      run: null,
      freeze: false,
      p: null,
      fullQuality: false,
      chatMode: null,
      relayLabelsOff: false,
      recovery: null,
      recoverySource: null,
      profile: null,
      profileSpace: null,
    });
  });

  it("reads scenario and route", () => {
    const params = parsePreviewUrl("?scenario=voice-connected&route=%2Fspaces");
    expect(params.scenario).toBe("voice-connected");
    expect(params.route).toBe("/spaces");
  });

  it("rejects a route that does not start with a slash", () => {
    expect(parsePreviewUrl("?route=spaces").route).toBeNull();
  });

  it("prefers look over its theme alias, and falls back to theme when look is absent", () => {
    expect(parsePreviewUrl("?look=sky-light&theme=night-dark").look).toBe("sky-light");
    expect(parsePreviewUrl("?theme=night-dark").look).toBe("night-dark");
  });

  it("rejects a look id outside the pattern", () => {
    expect(parsePreviewUrl("?look=Sky-Light").look).toBeNull();
    expect(parsePreviewUrl("?look=").look).toBeNull();
    expect(parsePreviewUrl(`?look=${"a".repeat(41)}`).look).toBeNull();
  });

  it("reads an exact supported locale, and rejects anything else", () => {
    for (const locale of ["en", "tr", "de", "es", "fr", "pt-BR"] as const) {
      expect(parsePreviewUrl(`?locale=${locale}`).locale).toBe(locale);
    }
    expect(parsePreviewUrl("?locale=ja").locale).toBeNull();
    expect(parsePreviewUrl("?locale=pt-br").locale).toBeNull();
    expect(parsePreviewUrl("?locale=fr-CA").locale).toBeNull();
  });

  it("parses and caps delay", () => {
    expect(parsePreviewUrl("?delay=250").delayMs).toBe(250);
    expect(parsePreviewUrl("?delay=999999999").delayMs).toBe(600_000);
    expect(parsePreviewUrl("?delay=-5").delayMs).toBeNull();
    expect(parsePreviewUrl("?delay=soon").delayMs).toBeNull();
  });

  it("reads clock=live and nothing else as the live clock", () => {
    expect(parsePreviewUrl("?clock=live").liveClock).toBe(true);
    expect(parsePreviewUrl("?clock=anchored").liveClock).toBe(false);
  });

  it("reads quality=full and nothing else as full quality", () => {
    expect(parsePreviewUrl("?quality=full").fullQuality).toBe(true);
    expect(parsePreviewUrl("?quality=auto").fullQuality).toBe(false);
    expect(parsePreviewUrl("").fullQuality).toBe(false);
  });

  it("reads relayLabels=off and nothing else as Relay's icon-only row", () => {
    expect(parsePreviewUrl("?relayLabels=off").relayLabelsOff).toBe(true);
    expect(parsePreviewUrl("?relayLabels=on").relayLabelsOff).toBe(false);
    expect(parsePreviewUrl("").relayLabelsOff).toBe(false);
  });

  it("reads run, including the none sentinel, verbatim", () => {
    expect(parsePreviewUrl("?run=onboarding-happy-path").run).toBe("onboarding-happy-path");
    expect(parsePreviewUrl("?run=none").run).toBe("none");
  });

  it("reads freeze=1 and nothing else as frozen", () => {
    expect(parsePreviewUrl("?freeze=1").freeze).toBe(true);
    expect(parsePreviewUrl("?freeze=true").freeze).toBe(false);
  });

  it("parses p as a fraction in [0, 1], rejecting out-of-range or non-numeric values", () => {
    expect(parsePreviewUrl("?freeze=1&p=0.4").p).toBe(0.4);
    expect(parsePreviewUrl("?p=0").p).toBe(0);
    expect(parsePreviewUrl("?p=1").p).toBe(1);
    expect(parsePreviewUrl("?p=1.5").p).toBeNull();
    expect(parsePreviewUrl("?p=-0.1").p).toBeNull();
    expect(parsePreviewUrl("?p=soon").p).toBeNull();
  });

  it("reads recovery phase and source strictly", () => {
    expect(parsePreviewUrl("?recovery=fetching_history&recoverySource=file").recovery).toBe("fetching_history");
    expect(parsePreviewUrl("?recoverySource=friend").recoverySource).toBe("friend");
    expect(parsePreviewUrl("?recovery=ready").recovery).toBeNull();
    expect(parsePreviewUrl("?recoverySource=other").recoverySource).toBeNull();
  });

  it("accepts a leading question mark or a bare query string the same way", () => {
    expect(parsePreviewUrl("scenario=default")).toEqual(parsePreviewUrl("?scenario=default"));
  });
});
