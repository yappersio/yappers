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
      "They will have full access to your desktop on the shared screen and can open any app or setting there, even with system shortcuts off.",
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
    expect(textContent(parseMarkup(markup))).toContain("They will have full access to your desktop on the shared screen and can open any app or setting there, even with system shortcuts off.");
    expect(textContent(parseMarkup(markup))).toContain("Ctrl+Alt+Del can't be sent.");
  });

  it("says whether the requester is a contact and shows the account code", () => {
    const accountId = "ab12cd34ef560718".padEnd(64, "0");
    const friendMarkup = render(
      <ControlGrantDialogView
        name="Ada"
        accountId={accountId}
        contact
        glow
        allowShortcuts={false}
        onGlow={() => undefined}
        onAllowShortcuts={() => undefined}
        onDecline={() => undefined}
        onAllow={() => undefined}
        inline
      />,
    );
    expect(textContent(parseMarkup(friendMarkup))).toContain("In your contacts");
    expect(textContent(parseMarkup(friendMarkup))).toContain("Account code AB12 CD34 EF56 0718");
    expect(friendMarkup).toContain("lucide-badge-check");
    const strangerMarkup = render(
      <ControlGrantDialogView
        name="Ada"
        accountId={accountId}
        contact={false}
        glow={false}
        allowShortcuts={false}
        onGlow={() => undefined}
        onAllowShortcuts={() => undefined}
        onDecline={() => undefined}
        onAllow={() => undefined}
        inline
      />,
    );
    expect(textContent(parseMarkup(strangerMarkup))).toContain("Not in your contacts");
    expect(textContent(parseMarkup(strangerMarkup))).toContain("Account code AB12 CD34 EF56 0718");
  });

  it("says when this platform is not verified for remote control", () => {
    const markup = render(
      <ControlGrantDialogView
        name="Ada"
        glow
        allowShortcuts={false}
        availability="unverified"
        onGlow={() => undefined}
        onAllowShortcuts={() => undefined}
        onDecline={() => undefined}
        onAllow={() => undefined}
        inline
      />,
    );
    expect(textContent(parseMarkup(markup))).toContain(
      "Remote control isn't available on this platform yet.",
    );
    const allow = byRole(markup, "button", enCatalog.screenShare.controlAllow);
    expect(allow?.attrs["aria-disabled"]).toBe("true");
    expect(enCatalog.screenShare.controlEnded("hook_lost")).toBe(
      "Control ended: the input hooks stopped responding",
    );
  });

  it("refuses control when Yappers runs elevated and says why", () => {
    const markup = render(
      <ControlGrantDialogView
        name="Ada"
        glow
        allowShortcuts={false}
        availability="elevated"
        onGlow={() => undefined}
        onAllowShortcuts={() => undefined}
        onDecline={() => undefined}
        onAllow={() => undefined}
        inline
      />,
    );
    expect(textContent(parseMarkup(markup))).toContain(
      "Yappers is running as administrator. Restart it normally to allow control.",
    );
    const allow = byRole(markup, "button", enCatalog.screenShare.controlAllow);
    expect(allow?.attrs["aria-disabled"]).toBe("true");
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
