import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { byRole, countRole, isChecked, parseMarkup, textContent } from "../../test/markup";

import { ControlGrantDialogView } from "./ControlRequestToasts";
import { ControlGlowSwitch } from "./ControlGlowSwitch";
import { ControlBannerView } from "./StreamControl";

function render(node: React.ReactNode): string {
  return renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}>{node}</I18nProvider>);
}

describe("the sharer's control request", () => {
  it("names the person and says plainly what a grant means", () => {
    const text = enCatalog.screenShare;
    expect(text.controlRequestTitle("Ada")).toBe(
      "Ada wants to control your mouse and keyboard.",
    );
    expect(text.controlRequestBody).toBe(
      "They will be able to do anything you can on this computer.",
    );
    expect(text.controlCtrlAltDel).toBe("Ctrl+Alt+Del can't be sent.");

    const markup = render(
      <ControlGrantDialogView
        name="Ada"
        glow
        allowShortcuts={false}
        onGlow={() => undefined}
        onAllowShortcuts={() => undefined}
        onDecline={() => undefined}
        onAllow={() => undefined}
        inline
      />,
    );
    expect(textContent(parseMarkup(markup))).toContain("Ada wants to control your mouse and keyboard.");
    expect(textContent(parseMarkup(markup))).toContain("They will be able to do anything you can on this computer.");
    expect(textContent(parseMarkup(markup))).toContain("Ctrl+Alt+Del can't be sent.");
  });

  it("offers the glow toggle on and the shortcut toggle off by default", () => {
    const markup = render(
      <ControlGrantDialogView
        name="Ada"
        glow
        allowShortcuts={false}
        onGlow={() => undefined}
        onAllowShortcuts={() => undefined}
        onDecline={() => undefined}
        onAllow={() => undefined}
        inline
      />,
    );
    expect(countRole(markup, "switch")).toBe(2);
    expect(isChecked(markup, enCatalog.screenShare.controlGlow)).toBe(true);
    expect(isChecked(markup, enCatalog.screenShare.controlAllowShortcuts)).toBe(false);
    expect(textContent(parseMarkup(markup))).toContain("Allow system shortcuts");
  });

  it("shows the Accessibility step and keeps Allow off until it is given", () => {
    const markup = render(
      <ControlGrantDialogView
        name="Ada"
        glow
        allowShortcuts={false}
        availability="accessibility"
        onGlow={() => undefined}
        onAllowShortcuts={() => undefined}
        onDecline={() => undefined}
        onAllow={() => undefined}
        inline
      />,
    );
    expect(textContent(parseMarkup(markup))).toContain(
      "Allow Yappers in Privacy & Security → Accessibility",
    );
    const allow = byRole(markup, "button", enCatalog.screenShare.controlAllow);
    expect(allow?.attrs["aria-disabled"]).toBe("true");
    expect(countRole(markup, "button")).toBeGreaterThanOrEqual(3);
  });

  it("keeps the settings switch and the four choices", () => {
    const markup = render(<ControlGlowSwitch />);
    expect(countRole(markup, "switch")).toBe(1);
    expect(isChecked(markup, enCatalog.screenShare.controlGlow)).toBe(true);
    expect(countRole(markup, "button")).toBe(0);
    const dialog = render(
      <ControlGrantDialogView
        name="Ada"
        glow
        allowShortcuts
        onGlow={() => undefined}
        onAllowShortcuts={() => undefined}
        onDecline={() => undefined}
        onAllow={() => undefined}
        inline
      />,
    );
    expect(countRole(dialog, "button")).toBeGreaterThanOrEqual(3);
    expect(textContent(parseMarkup(dialog))).toContain("Decline");
    expect(textContent(parseMarkup(dialog))).toContain("Allow");
  });
});

describe("who controls", () => {
  it("says so on every viewer's tile", () => {
    const markup = render(<ControlBannerView name="Ada" />);
    expect(textContent(parseMarkup(markup))).toContain("Ada is controlling");
  });
});
