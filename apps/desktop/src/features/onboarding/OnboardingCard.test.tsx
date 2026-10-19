import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { Onboarding } from "./Onboarding";
import { OnboardingCard } from "./OnboardingCard";

function render(node: ReactNode): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      {node}
    </I18nProvider>,
  );
}

const CARD_ROOT = /<(?:section|form)[^>]*data-scope="onboarding-card" data-part="root"[^>]*>/;

function rootAttrs(html: string): string {
  return CARD_ROOT.exec(html)?.[0] ?? "";
}

describe("the journey frame", () => {
  it("marks a journey card, its entrance and where it stands on the path", () => {
    const root = rootAttrs(render(<OnboardingCard step="backup" path="create" title="Backup" />));
    expect(root).toContain('data-kind="journey"');
    expect(root).toContain('data-motion="forward"');
    expect(root).toContain("--onb-steps:7");
    expect(root).toContain("--onb-step:5");
  });

  it("counts the shorter import and pair paths", () => {
    const root = rootAttrs(render(<OnboardingCard step="ready" path="pair" title="Ready" />));
    expect(root).toContain("--onb-steps:4");
    expect(root).toContain("--onb-step:4");
  });

  it("keeps startup and recovery cards notices that size to their content and never move", () => {
    const root = rootAttrs(render(<OnboardingCard title="This device needs recovery" />));
    expect(root).toContain('data-kind="notice"');
    expect(root).toContain('data-motion="none"');
    expect(root).not.toContain("--onb-steps");
  });

  it("puts a hero above the header when it has one (the lock screen's clock), and nothing when it has none", () => {
    const withHero = render(
      <OnboardingCard title="Locked" hero={<time>4:48 PM</time>} />,
    );
    expect(withHero).toContain('data-scope="onboarding-card" data-part="hero"');
    expect(withHero.indexOf("4:48 PM")).toBeGreaterThan(-1);
    expect(withHero.indexOf('data-part="hero"')).toBeLessThan(withHero.indexOf('data-part="title"'));
    expect(render(<OnboardingCard title="Locked" />)).not.toContain('data-part="hero"');
  });

  it("paints the handoff's stand-in without an entrance", () => {
    const root = rootAttrs(
      render(<OnboardingCard step="ready" path="create" title="Ready" ghost />),
    );
    expect(root).toContain('data-motion="none"');
    expect(root).toContain('aria-hidden="true"');
  });
});

describe("entry", () => {
  const html = render(
    <Onboarding
      stage={{ kind: "entry" }}
      onCreate={() => {}}
      onImported={() => {}}
      onSelectImport={() => {}}
      onReturnToEntry={() => {}}
      onReturnToExperience={() => {}}
    />,
  );

  it("names both paths, each with its own actions", () => {
    expect(byRole(html, "region", "I’m new to Yappers")).not.toBeNull();
    expect(byRole(html, "region", "I already have Yappers")).not.toBeNull();
    expect(html.match(/data-part="choice-actions"/g)).toHaveLength(2);
    expect(byRole(html, "button", "Create an account")?.attrs["data-variant"]).toBe("primary");
    expect(byRole(html, "button", "Import with my recovery words")).not.toBeNull();
    expect(byRole(html, "button", "Pair this device with another")).not.toBeNull();
  });

  it("leads with what the step offers", () => {
    expect(html).toContain(
      "Start a new account, or bring the one you already have to this device.",
    );
  });
});
