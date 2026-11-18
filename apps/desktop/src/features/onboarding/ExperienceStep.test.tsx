import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { ExperienceStep } from "./ExperienceStep";
import { stepperSteps } from "./OnboardingCard";
import { onboardingMessages } from "../../i18n/catalogs/en/onboarding";

function render(back?: { label: string; onBack(): void }): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ExperienceStep onContinue={() => {}} back={back} />
    </I18nProvider>,
  );
}

describe("pick your experience", () => {
  it("places the onboarding picker in the lg card, named by the step's title", () => {
    const html = render();
    expect(html).toMatch(/data-scope="onboarding-card" data-part="root" data-size="lg" data-step="experience"/);
    const title = /<h1 id="([^"]+)"[^>]*data-type="display"[^>]*>.*?Pick your experience<\/h1>/.exec(html);
    expect(title).not.toBeNull();
    expect(html).toContain('data-scope="experience-picker" data-part="root" data-variant="onboarding"');
    expect(html).toContain(`aria-labelledby="${title?.[1] ?? ""}"`);
    expect(html).toContain("You can change your look in Settings.");
  });

  it("offers the seven experiences as radios and Continue as the primary action", () => {
    const html = render();
    expect(html.match(/type="radio"/g)).toHaveLength(7);
    expect(html).toMatch(/<button[^>]*data-variant="primary"[^>]*>/);
    expect(html).toContain(">Continue<");
    // The picker in onboarding has no day-and-night switch.
    expect(html).not.toContain('data-part="day-night"');
  });

  it("offers Back to {label} only when another account exists", () => {
    expect(render()).not.toContain("Back to Deniz");
    expect(render({ label: "Back to Deniz", onBack: () => undefined })).toContain(
      'aria-label="Back to Deniz"',
    );
  });

  it("marks Experience as the current step of the create path", () => {
    const html = render();
    expect(html).toMatch(/aria-current="step"[^>]*data-state="current"/);
    const steps = stepperSteps("create", "experience", onboardingMessages);
    expect(steps.map((step) => step.status)).toEqual([
      "current",
      "upcoming",
      "upcoming",
      "upcoming",
      "upcoming",
      "upcoming",
      "upcoming",
    ]);
  });
});

describe("the journey paths", () => {
  it("replaces Account and Backup with Import or Pair, without a Profile step", () => {
    expect(stepperSteps("import", "import", onboardingMessages).map((step) => step.label)).toEqual([
      "Experience",
      "Connection",
      "Import",
      "Password",
      "Ready",
    ]);
    expect(stepperSteps("pair", "ready", onboardingMessages).map((step) => step.status)).toEqual([
      "done",
      "done",
      "done",
      "current",
    ]);
  });
});
