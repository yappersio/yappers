import { describe, expect, it } from "vitest";
import { recoveryRevealError } from "./recoveryRevealError";
import { recoveryMessages as en } from "../../i18n/catalogs/en/recovery";
import { recoveryMessages as tr } from "../../i18n/catalogs/tr/recovery";

describe("recovery reveal errors", () => {
  for (const text of [en, tr]) {
    it("maps password, availability, and unexpected errors to localized copy", () => {
      expect(recoveryRevealError("app_password_wrong", text)).toBe(text.showWordsWrongPassword);
      expect(recoveryRevealError("app_password_throttled", text)).toBe(text.showWordsWait);
      expect(recoveryRevealError("not_admin_device", text)).toBe(text.showWordsUnavailable);
      expect(recoveryRevealError("root_unavailable", text)).toBe(text.showWordsUnavailable);
      expect(recoveryRevealError("unexpected", text)).toBe(text.showWordsFailed);
    });
  }
});
