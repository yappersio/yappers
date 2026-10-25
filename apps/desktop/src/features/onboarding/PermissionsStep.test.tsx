import { Mic } from "lucide-react";
import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { onboardingMessages } from "../../i18n/catalogs/en/onboarding";
import { byRole } from "../../test/markup";

import { stepperSteps } from "./OnboardingCard";
import { PermissionRow, PermissionsStep, permissionGrant, type Permission, type PermissionGrant } from "./PermissionsStep";

const IDLE: Permission = { read: async () => "ask", request: async () => "granted", openSettings: () => {} };

function render(node: ReactElement, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>{node}</I18nProvider>);
}
function row(grant: PermissionGrant) {
  return render(<ul><PermissionRow icon={<Mic />} name="Microphone" hint="For calls and voice rooms" grant={grant} permission={IDLE} onGrant={() => {}} /></ul>);
}

describe("permissionGrant", () => {
  it("reads a grant, a question the system can still ask, and one only Settings can answer", () => {
    expect(permissionGrant({ permissionGranted: true, canRequest: false })).toBe("granted");
    expect(permissionGrant({ permissionGranted: false, canRequest: true })).toBe("ask");
    expect(permissionGrant({ permissionGranted: false, canRequest: false })).toBe("settings");
  });
});

describe("PermissionsStep", () => {
  it("asks for the microphone and notifications, with Continue always open", () => {
    const html = render(<PermissionsStep onContinue={() => {}} onBack={() => {}} />);
    expect(html).toContain("Allow the microphone and notifications");
    expect(html).toContain("Microphone");
    expect(html).toContain("Notifications");
    expect(byRole(html, "button", "Continue")).not.toBeNull();
    expect(byRole(html, "button", "Back")).not.toBeNull();
  });

  it("speaks Turkish", () => {
    const html = render(<PermissionsStep onContinue={() => {}} onBack={() => {}} />, "tr");
    expect(html).toContain("Mikrofona ve bildirimlere izin ver");
    expect(byRole(html, "button", "Devam et")).not.toBeNull();
  });

  it("offers Allow while the system can ask, Open Settings once it cannot, and shows a grant", () => {
    expect(byRole(row("ask"), "button", "Allow: Microphone")).not.toBeNull();
    expect(byRole(row("settings"), "button", "Open Settings: Microphone")).not.toBeNull();
    const granted = row("granted");
    expect(granted).toContain("Allowed");
    expect(byRole(granted, "button")).toBeNull();
    expect(byRole(row("checking"), "button")).toBeNull();
    expect(row("unavailable")).toBe("<ul></ul>");
  });

  it("is the phone's step after the chat mode", () => {
    const ids = stepperSteps("create", "permissions", onboardingMessages, true).map(step => step.id);
    expect(ids.slice(0, 5)).toEqual(["experience", "connection-privacy", "chat-mode", "permissions", "account"]);
    expect(stepperSteps("create", "experience", onboardingMessages).map(step => step.id)).not.toContain("permissions");
  });
});
