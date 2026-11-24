import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { saveAccountNoticeLanguage } from "../../bridge/accountNoticeBridge";
import { I18nProvider, useI18n } from "../../i18n/I18nProvider";
import { languageOptions } from "../../i18n/languageOptions";
import { enCatalog } from "../../i18n/catalogs/en";
import { readLocalePreference, type LocalePreference } from "../../i18n/localePreference";
import { ExperienceStep } from "./ExperienceStep";
import { stepperSteps } from "./OnboardingCard";
import { onboardingMessages } from "../../i18n/catalogs/en/onboarding";

vi.mock("../../bridge/accountNoticeBridge", () => ({
  saveAccountNoticeLanguage: vi.fn().mockResolvedValue(undefined),
}));

function fakeStorage(initial: Record<string, string> = {}): Storage {
  const values = new Map(Object.entries(initial));
  return {
    get length() {
      return values.size;
    },
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
    removeItem: (key: string) => {
      values.delete(key);
    },
    clear: () => values.clear(),
    key: (index: number) => Array.from(values.keys())[index] ?? null,
  };
}

type ContextValue = ReturnType<typeof useI18n>;

function Probe({ onValue }: { onValue: (value: ContextValue) => void }) {
  onValue(useI18n());
  return null;
}

function render(
  back?: { label: string; onBack(): void },
  preference: LocalePreference = "en",
  systemLanguages: readonly string[] = ["en"],
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={preference} systemLanguages={systemLanguages}>
      <ExperienceStep onContinue={() => {}} back={back} />
    </I18nProvider>,
  );
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.mocked(saveAccountNoticeLanguage).mockClear();
});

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

describe("the onboarding language picker", () => {
  it("starts on the device language, through preferredLocale", () => {
    const html = render(undefined, "system", ["de-AT"]);
    expect(html).toContain('data-scope="onboarding" data-part="language"');
    expect(html).toContain('role="combobox"');
    expect(html).toContain('data-visibility="hidden"');
    expect(html).toContain(">Deutsch<");
  });

  it("offers every shipped language in its own name and in the current UI language", () => {
    expect(languageOptions(enCatalog.settings).map((language) => [language.locale, language.nativeName, language.translatedName]))
      .toEqual([
        ["en", "English", "English"],
        ["tr", "Türkçe", "Turkish"],
        ["de", "Deutsch", "German"],
        ["es", "Español", "Spanish"],
        ["fr", "Français", "French"],
        ["pt-BR", "Português (Brasil)", "Portuguese (Brazil)"],
      ]);
  });

  it("stores a chosen language, and a fresh mount renders onboarding in it", () => {
    const storage = fakeStorage();
    vi.stubGlobal("localStorage", storage);
    let captured: ContextValue | null = null;
    renderToStaticMarkup(
      <I18nProvider initialPreference="system" systemLanguages={["de-AT"]}>
        <Probe onValue={(value) => { captured = value; }} />
        <ExperienceStep onContinue={() => {}} />
      </I18nProvider>,
    );
    expect(captured).not.toBeNull();
    try {
      (captured as ContextValue | null)?.setPreference("tr");
    } catch {
      // `renderToStaticMarkup` has no live fiber tree; persistence happens before the state update.
    }
    expect(storage.getItem("hub.locale.v1")).toBe("tr");
    expect(readLocalePreference(() => storage)).toBe("tr");

    const next = render(undefined, readLocalePreference(() => storage), ["de-AT"]);
    expect(next).toContain("Devam et");
    expect(next).toContain("Türkçe");
  });
});
