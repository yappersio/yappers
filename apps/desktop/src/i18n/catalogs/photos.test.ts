import { describe, expect, it } from "vitest";

import type { PhotoEncodeFailure } from "../../shared/ui/photo/photoEncoding";
import type { PhotoReadError } from "../../shared/ui/photo/photoSource";

import { enCatalog } from "./en";
import { platformVaultErrorMessage as enVaultMessage } from "./en/feedback";
import { trCatalog } from "./tr";
import { presentCommandError } from "../commandErrors";
import { platformVaultErrorMessage as trVaultMessage } from "./tr/feedback";

const BACKEND_CODES = [
  "profile_avatar_empty",
  "profile_avatar_too_large",
  "profile_avatar_unsupported_type",
  "profile_avatar_animated",
  "profile_avatar_dimensions",
  "profile_avatar_malformed",
  "profile_avatar_unavailable",
] as const;

const READ_ERRORS: readonly PhotoReadError[] = [
  "empty",
  "file_too_big",
  "not_an_image",
  "too_many_pixels",
  "too_small",
  "unreadable",
];

const ENCODE_FAILURES: readonly PhotoEncodeFailure[] = ["too_large", "unsupported", "aborted"];

describe.each([
  ["English", enCatalog.photos, enVaultMessage],
  ["Turkish", trCatalog.photos, trVaultMessage],
] as const)("the photo messages in %s", (_language, photos, vaultMessage) => {
  it("gives every backend refusal of a profile photo its own friendly line", () => {
    const generic = photos.saveError("something_unheard_of");
    const lines = BACKEND_CODES.map((code) => photos.saveError(code));
    for (const line of lines) {
      expect(line.length).toBeGreaterThan(10);
      expect(line).not.toBe(generic);
    }
    expect(new Set(lines).size).toBe(BACKEND_CODES.length);
  });

  it("falls back to one generic line for a code it does not know and for no code at all", () => {
    const locale = _language === "Turkish" ? "tr" : "en";
    expect(presentCommandError(locale, "nope").message).toBe(presentCommandError(locale, null).message);
    expect(photos.saveError("nope")).toContain("nope");
    expect(photos.saveError(null)).toContain("backend_unavailable");
    expect(photos.saveError("nope").length).toBeGreaterThan(5);
  });

  it("keeps the OS key vault's actionable words for its own codes", () => {
    const vault = photos.saveError("platform_vault_unavailable");
    expect(vault).not.toBe(photos.saveError("nope"));
    expect(vault).toBe(vaultMessage("platform_vault_unavailable"));
  });

  it("explains every way a picture can fail to open, each differently", () => {
    const lines = READ_ERRORS.map((reason) => photos.readError(reason));
    expect(new Set(lines).size).toBe(READ_ERRORS.length);
    for (const line of lines) expect(line.length).toBeGreaterThan(10);
  });

  it("explains every way a cropped picture can fail to be prepared, each differently", () => {
    const lines = ENCODE_FAILURES.map((reason) => photos.encodeError(reason));
    expect(new Set(lines).size).toBe(ENCODE_FAILURES.length);
  });

  it("formats the zoom as a percentage", () => {
    expect(photos.zoomValue(1)).toContain("100");
    expect(photos.zoomValue(2.5)).toContain("250");
  });
});

describe("the two languages", () => {
  it("say different things for every error", () => {
    for (const code of BACKEND_CODES) {
      expect(trCatalog.photos.saveError(code)).not.toBe(enCatalog.photos.saveError(code));
    }
    for (const reason of READ_ERRORS) {
      expect(trCatalog.photos.readError(reason)).not.toBe(enCatalog.photos.readError(reason));
    }
    for (const reason of ENCODE_FAILURES) {
      expect(trCatalog.photos.encodeError(reason)).not.toBe(enCatalog.photos.encodeError(reason));
    }
  });
});
