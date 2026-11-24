import { describe, expect, it } from "vitest";

import { enCatalog } from "../../../i18n/catalogs/en";
import { trCatalog } from "../../../i18n/catalogs/tr";

import { leaveImportRequest } from "./importRequests";

describe("leaveImportRequest", () => {
  it("asks before Back erases the typed recovery words, as Clear does", () => {
    const request = leaveImportRequest(enCatalog.onboarding);
    expect(request.title).toBe("Go back and clear the words?");
    expect(request.description).toBe(
      "Every word you typed on this screen is removed when you leave it.",
    );
    expect(request.confirmLabel).toBe("Go back");
    // It only asks: leaving is the caller's, once the person says yes.
    expect(request.action).toBeUndefined();
  });

  it("asks in Turkish too", () => {
    const request = leaveImportRequest(trCatalog.onboarding);
    expect(request.title).toBe("Geri dönülsün ve kelimeler silinsin mi?");
    expect(request.confirmLabel).toBe("Geri dön");
  });

  it("says what Clear says about the words, so the two agree", () => {
    const shared = "Every word you typed on this screen is removed";
    expect(enCatalog.onboarding.clearSeedConfirmBody).toContain(shared);
    expect(leaveImportRequest(enCatalog.onboarding).description).toContain(shared);
  });
});
