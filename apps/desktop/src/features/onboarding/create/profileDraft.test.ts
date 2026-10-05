import { describe, expect, it } from "vitest";

import {
  analyzeProfileDraft,
  MAX_DISPLAY_NAME_BYTES,
  MAX_PROFILE_STATUS_GRAPHEMES,
  MAX_PROFILE_TEXT_BYTES,
} from "./profileDraft";

describe("optional create-session profile draft", () => {
  it("normalizes fields and preserves empty optional clears", () => {
    expect(
      analyzeProfileDraft("  Deniz   Ada  ", "  ", "  Deep   work "),
    ).toMatchObject({
      displayName: "Deniz Ada",
      about: "",
      status: "Deep work",
      errorCode: null,
      canSubmit: true,
    });
  });

  it("requires a display name only when profile save is chosen", () => {
    expect(analyzeProfileDraft("  ", "", "").errorCode).toBe(
      "invalid_display_name",
    );
  });

  it("counts Unicode grapheme clusters instead of code units", () => {
    const status = "👨‍👩‍👧‍👦".repeat(MAX_PROFILE_STATUS_GRAPHEMES);
    const analysis = analyzeProfileDraft("Deniz", "", status);

    expect(analysis.statusGraphemes).toBe(MAX_PROFILE_STATUS_GRAPHEMES);
    expect(analysis.canSubmit).toBe(true);
  });

  it("rejects overlong and control-bearing status text", () => {
    expect(
      analyzeProfileDraft(
        "Deniz",
        "",
        "a".repeat(MAX_PROFILE_STATUS_GRAPHEMES + 1),
      ).errorCode,
    ).toBe("profile_status_too_long");
    expect(analyzeProfileDraft("Deniz", "", "Busy\nAway").errorCode).toBe(
      "invalid_profile_status",
    );
  });

  it("bounds the name and About by their UTF-8 bytes, as the backend does", () => {
    // Two UTF-8 bytes each.
    const twoByte = String.fromCodePoint(0xfc);
    const name = twoByte.repeat(MAX_DISPLAY_NAME_BYTES / 2);
    expect(analyzeProfileDraft(name, "", "")).toMatchObject({
      displayNameBytes: MAX_DISPLAY_NAME_BYTES,
      errorCode: null,
    });
    expect(analyzeProfileDraft(`${name}a`, "", "").errorCode).toBe("display_name_too_long");
    const about = "a".repeat(MAX_PROFILE_TEXT_BYTES);
    expect(analyzeProfileDraft("Deniz", ` ${about} `, "").aboutBytes).toBe(MAX_PROFILE_TEXT_BYTES);
    expect(analyzeProfileDraft("Deniz", `${about}${twoByte}`, "").errorCode).toBe(
      "profile_text_too_long",
    );
  });
});
