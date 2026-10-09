import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { LockButtonView } from "./LockButton";

function render(visible: boolean, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <LockButtonView visible={visible} onLock={() => undefined} />
    </I18nProvider>,
  );
}

describe("the lock button", () => {
  it("is not there without an app password, so the device looks as it always did", () => {
    expect(render(false)).toBe("");
  });

  it("is a button named Lock Yappers with its key, once a password is set", () => {
    const button = byRole(render(true), "button", "Lock Yappers");
    expect(button).not.toBeNull();
    expect(button?.attrs["aria-keyshortcuts"]).toBe("Control+L");
  });

  it("speaks Turkish", () => {
    expect(byRole(render(true, "tr"), "button", "Yappers'\u0131 kilitle")).not.toBeNull();
  });
});
