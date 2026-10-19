import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { enCatalog } from "../../../i18n/catalogs/en";
import { trCatalog } from "../../../i18n/catalogs/tr";
import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole } from "../../../test/markup";
import { PasswordStep } from "./PasswordStep";
import { decidePasswordStep, passwordStepError } from "./passwordStepModel";

function render(path: "create" | "import", locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <PasswordStep path={path} onSubmit={async () => null} onBack={() => undefined} />
    </I18nProvider>,
  );
}

const CARD_ROOT = /<(?:section|form)[^>]*data-scope="onboarding-card" data-part="root"[^>]*>/;

describe("onboarding's password step", () => {
  it("is optional: a skip beside the primary button, and a line that it can be set later", () => {
    const html = render("create");
    expect(html).toContain("Protect this app with a password");
    expect(html).toContain("Optional.");
    expect(html).toContain("You can set, change or remove it later in Settings &gt; Privacy.");
    expect(byRole(html, "button", "Skip for now")).not.toBeNull();
    expect(byRole(html, "button", "Continue")?.attrs["data-variant"]).toBe("primary");
  });

  it("asks for the password twice, with a strength hint and the warning that there is no reset", () => {
    const html = render("create");
    expect(html).toContain("New password");
    expect(html).toContain("Repeat the password");
    expect(byRole(html, "meter", "Password strength")).not.toBeNull();
    expect(html).toContain("There is no reset");
    expect(html).toContain("restore your account from its recovery words");
  });

  it("sits between the account and the recovery words on the create path", () => {
    const root = CARD_ROOT.exec(render("create"))?.[0] ?? "";
    expect(root).toContain('data-step="password"');
    // Experience, Connection privacy, Account, Password, Backup, Profile, Ready.
    expect(root).toContain("--onb-steps:7");
    expect(root).toContain("--onb-step:4");
    expect(render("create")).toContain("Password");
  });

  it("imports from the same step on the import path, after the words", () => {
    const html = render("import");
    const root = CARD_ROOT.exec(html)?.[0] ?? "";
    // Experience, Connection privacy, Import, Password, Ready.
    expect(root).toContain("--onb-steps:5");
    expect(root).toContain("--onb-step:4");
    expect(byRole(html, "button", "Import")?.attrs["data-variant"]).toBe("primary");
    expect(byRole(html, "button", "Continue")).toBeNull();
  });

  it("goes back, and speaks Turkish", () => {
    expect(byRole(render("create"), "button", "Back")).not.toBeNull();
    const html = render("create", "tr");
    expect(html).toContain("Yappers&#x27;ı parolayla koru");
    expect(byRole(html, "button", "\u015eimdilik ge\u00e7")).not.toBeNull();
    expect(byRole(html, "button", "Devam et")).not.toBeNull();
    expect(html).not.toContain("Skip for now");
    expect(render("import", "tr")).toContain("\u0130\u00e7e aktar");
  });
});

describe("what the step does with what was typed", () => {
  it("creates or imports with the password when it is one and typed twice the same", () => {
    expect(decidePasswordStep("correct horse", "correct horse")).toEqual({
      kind: "send",
      password: "correct horse",
    });
  });

  it("sends nothing for an empty field, an over-long password, or two entries that differ", () => {
    expect(decidePasswordStep("", "")).toEqual({ kind: "problem", problem: "empty" });
    expect(decidePasswordStep("", "something")).toEqual({ kind: "problem", problem: "empty" });
    expect(decidePasswordStep("x".repeat(1025), "x".repeat(1025))).toEqual({
      kind: "problem",
      problem: "too_long",
    });
    expect(decidePasswordStep("correct horse", "correct hors")).toEqual({
      kind: "problem",
      problem: "mismatch",
    });
    expect(decidePasswordStep("correct horse", "")).toEqual({ kind: "problem", problem: "mismatch" });
  });

  it("takes the password as typed: spaces count, and nothing is trimmed", () => {
    expect(decidePasswordStep(" a ", " a ")).toEqual({ kind: "send", password: " a " });
    expect(decidePasswordStep(" a ", "a")).toEqual({ kind: "problem", problem: "mismatch" });
  });
});

describe("what a failure of the step says", () => {
  const cases: [string, string][] = [
    ["app_password_too_long", enCatalog.lock.refusal("app_password_too_long")],
    ["app_password_keystore_unavailable", enCatalog.lock.refusal("app_password_keystore_unavailable")],
    ["invalid_seed_phrase", enCatalog.onboarding.error("invalid_seed_phrase")],
    ["account_exists", "An account already exists on this device."],
  ];

  it("tells the app password's codes in the lock's words, and the rest in onboarding's", () => {
    for (const [code, expected] of cases) {
      expect(passwordStepError(enCatalog.lock, enCatalog.onboarding, code), code).toBe(expected);
    }
  });

  it("does so in Turkish too", () => {
    expect(passwordStepError(trCatalog.lock, trCatalog.onboarding, "app_password_too_long")).toBe(
      trCatalog.lock.refusal("app_password_too_long"),
    );
    expect(passwordStepError(trCatalog.lock, trCatalog.onboarding, "invalid_seed_phrase")).toBe(
      trCatalog.onboarding.error("invalid_seed_phrase"),
    );
  });
});
