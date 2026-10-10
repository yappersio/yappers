import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { DeadhandStatus } from "../../bridge/deadhandBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole } from "../../test/markup";
import { DeadhandDialogView, type DeadhandDialogViewProps } from "./DeadhandDialog";
import { initialForm, type DeadhandForm } from "./deadhandForm";
import { RecoveryProofFields } from "./RecoveryProofFields";

type Locale = "en" | "tr";

const STATUS: DeadhandStatus = {
  available: true,
  panicShortcut: null,
  duressSet: false,
  inactivityDays: null,
  lastUnlockedAtMs: null,
  wipeDueAtMs: null,
  recoveryWordsAvailable: true,
  seq: 1,
};

/** Positions 1, 4 and 9 of the phrase: "Word 2", "Word 5", "Word 10". */
const FORM: DeadhandForm = { ...initialForm(STATUS, () => 0), positions: [1, 4, 9] };

function render(overrides: Partial<DeadhandDialogViewProps> = {}, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <DeadhandDialogView
        open
        trigger="panic"
        mode="on"
        form={FORM}
        recoveryWordsAvailable
        outcome={null}
        waitMs={0}
        shortcutProblem={null}
        onChange={() => undefined}
        onCaptureKey={() => true}
        onSubmit={async () => undefined}
        onClose={() => undefined}
        portal={false}
        {...overrides}
      />
    </I18nProvider>,
  );
}

describe("turning a trigger on: the recovery check", () => {
  it("asks for the three words at the positions drawn, in secret fields, before the password", () => {
    const html = render();
    expect(html).toContain("Turn on the panic shortcut");
    expect(html).toContain("Show that you saved your recovery words");
    expect(html).toContain("Word 2");
    expect(html).toContain("Word 5");
    expect(html).toContain("Word 10");
    // Three words and the app password: four secret fields, each revealable.
    expect(html.match(/type="password"/gu)).toHaveLength(4);
    expect(html.indexOf("Word 10")).toBeLessThan(html.indexOf("App password"));
    expect(html).toContain("only way back into your account");
    expect(byRole(html, "button", "Use another device instead")).not.toBeNull();
    expect(byRole(html, "button", "Turn on")?.attrs["data-variant"]).toBe("danger");
  });

  it("offers only another device where this device holds no recovery words", () => {
    const html = render({
      form: { ...FORM, proofMode: "device" },
      recoveryWordsAvailable: false,
    });
    expect(html).not.toContain("Word 2");
    expect(html).toContain("This device does not hold your recovery words");
    expect(byRole(html, "button", "Enter recovery words instead")).toBeNull();
    expect(byRole(html, "button", "Use another device instead")).toBeNull();
    expect(html.match(/type="password"/gu)).toHaveLength(1);
  });

  it("lets the person swap the words for another device, and back", () => {
    const device = render({ form: { ...FORM, proofMode: "device" } });
    expect(device).not.toContain("Word 2");
    expect(device).toContain("Yappers checks that another device of your account is set up");
    expect(byRole(device, "button", "Enter recovery words instead")).not.toBeNull();
  });

  it("carries the words typed, not their hiding: the fields hold what was typed", () => {
    const html = render({ form: { ...FORM, words: ["ability", "above", "abuse"] } });
    expect(html).toContain('value="ability"');
    expect(html).toContain('value="above"');
    expect(html).toContain('value="abuse"');
  });

  it("asks for no proof when changing or turning off, only the password", () => {
    const change = render({ mode: "change", form: { ...FORM, shortcut: "Control+Alt+KeyP" } });
    expect(change).not.toContain("Show that you saved your recovery words");
    expect(change).toContain("Change the panic shortcut");
    expect(byRole(change, "button", "Save")).not.toBeNull();
    expect(byRole(change, "button", "Save")?.attrs["data-variant"]).toBe("primary");
    const off = render({ mode: "off" });
    expect(off).not.toContain("Show that you saved your recovery words");
    expect(off).toContain("Turn off the panic shortcut");
    expect(off).toContain("Nothing on this device is deleted.");
    expect(off).not.toContain("Shortcut");
    expect(byRole(off, "button", "Turn off")?.attrs["data-variant"]).toBe("primary");
    expect(off.match(/type="password"/gu)).toHaveLength(1);
  });
});

describe("each trigger's own field", () => {
  it("records the panic shortcut from a key press, and shows the one chosen as keys", () => {
    const empty = render();
    expect(empty).toContain("Choose a shortcut");
    expect(empty).toContain("Include Ctrl, Alt or Win");
    const chosen = render({ form: { ...FORM, shortcut: "Control+Alt+KeyP" } });
    expect(chosen).toContain("<kbd");
    expect(chosen).toContain(">Ctrl<");
    expect(chosen).toContain(">P<");
    // The line under it says why the last key press could not be one.
    expect(render({ shortcutProblem: "Add Ctrl, Alt or Win to that key." })).toContain(
      "Add Ctrl, Alt or Win to that key.",
    );
  });

  it("asks for the duress password twice and says when the two differ", () => {
    const html = render({ trigger: "duress", form: { ...FORM, duress: "one", repeat: "two" } });
    expect(html).toContain("Turn on the duress password");
    expect(html).toContain("Duress password");
    expect(html).toContain("Repeat the duress password");
    expect(html).toContain("The two duress passwords are not the same.");
    const same = render({ trigger: "duress", form: { ...FORM, duress: "one", repeat: "one" } });
    expect(same).not.toContain("are not the same");
    // Two duress fields, three words, the app password.
    expect(same.match(/type="password"/gu)).toHaveLength(6);
  });

  it("offers the periods for the inactivity wipe, the one chosen shown", () => {
    const html = render({ trigger: "inactivity", form: { ...FORM, days: 14 } });
    expect(html).toContain("Turn on the inactivity wipe");
    expect(html).toContain("Wipe after");
    expect(html).toContain("14 days");
  });
});

describe("what the dialog found wrong", () => {
  it("shows the line in the feedback slot, and holds the submit back while a wait runs", () => {
    const html = render({
      outcome: {
        line: "That password is not right. Try again in 4 seconds.",
        announced: "That password is not right.",
      },
      waitMs: 4_000,
    });
    expect(html).toContain("That password is not right. Try again in 4 seconds.");
    expect(html).toContain('data-tone="danger"');
    expect(html).toContain('role="alert"');
    expect(byRole(html, "button", "Turn on")?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(render(), "button", "Turn on")?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("shows no line when there is nothing to say", () => {
    expect(render()).not.toContain('data-part="feedback-notice"');
  });
});

describe("the recovery fields on their own", () => {
  function fields(mode: "words" | "device", wordsAvailable: boolean, locale: Locale = "en") {
    return renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <RecoveryProofFields
          mode={mode}
          wordsAvailable={wordsAvailable}
          positions={[0, 5, 11]}
          words={["", "", ""]}
          disabled={false}
          onWordChange={() => undefined}
          onModeChange={() => undefined}
        />
      </I18nProvider>,
    );
  }

  it("numbers the words from one, as the phrase is written", () => {
    const html = fields("words", true);
    expect(html).toContain("Word 1");
    expect(html).toContain("Word 6");
    expect(html).toContain("Word 12");
    expect(countRole(html, "textbox")).toBe(3);
  });

  it("shows the device path when the words are not on offer, even if words were asked for", () => {
    const html = fields("words", false);
    expect(html).not.toContain("Word 1");
    expect(html).toContain("This device does not hold your recovery words");
  });

  it("speaks Turkish", () => {
    const html = fields("words", true, "tr");
    expect(html).toContain("1. kelime");
    expect(html).toContain("12. kelime");
    expect(html).toContain("Kurtarma kelimelerini saklad\u0131\u011f\u0131n\u0131 g\u00f6ster");
  });
});

describe("in Turkish", () => {
  it("speaks Turkish, with none of the English left", () => {
    const html = render({}, "tr");
    expect(html).toContain("Panik k\u0131sayolunu a\u00e7");
    expect(html).toContain("Uygulama parolas\u0131");
    expect(html).toContain("Kurtarma kelimelerini");
    expect(html).not.toContain("Turn on");
    expect(html).not.toContain("App password");
    const off = render({ mode: "off", trigger: "duress" }, "tr");
    expect(off).toContain("Bask\u0131 parolas\u0131n\u0131 kapat");
  });
});
