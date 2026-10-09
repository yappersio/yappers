import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";
import { LockScreen } from "../lock/LockScreen";
import { PanicPromptView, type PanicPromptViewProps } from "./PanicPrompt";
import { panicStore } from "./panicStore";

type Locale = "en" | "tr";

function render(node: ReactNode, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {node}
    </I18nProvider>,
  );
}

function prompt(overrides: Partial<PanicPromptViewProps> = {}, locale: Locale = "en"): string {
  return render(
    <PanicPromptView
      password=""
      onPasswordChange={() => undefined}
      onSubmit={() => undefined}
      onCancel={() => undefined}
      pending={false}
      notice={null}
      announcement={{ text: "", id: 0 }}
      capsLock={false}
      onCapsLock={() => undefined}
      {...overrides}
    />,
    locale,
  );
}

function wipeButton(html: string) {
  return byRole(html, "button", "Wipe this device") ?? byRole(html, "button", "Bu cihazdaki verileri sil");
}

afterEach(() => panicStore.getState().hide());

describe("the panic prompt", () => {
  it("says in plain words what is lost, asks for the app password and nothing else", () => {
    const html = prompt();
    expect(html).toContain("Wipe this device?");
    expect(html).toContain("erases your account keys, messages, files and settings");
    expect(html).toContain("restarts Yappers as if it were just installed");
    // A call or transfer under way is one of the things a wipe ends.
    expect(html).toContain("A call or file transfer that is running ends.");
    expect(html).toContain("cannot be undone");
    expect(html).toContain("Enter your app password to go on.");
    expect(html).toMatch(/type="password"/u);
    expect(html).toContain("App password");
    expect(html).toContain("Show password");
    // One field: no shortcut, no proof, no second password.
    expect(html.match(/type="password"/gu)).toHaveLength(1);
  });

  it("offers Cancel and a danger button that wipes, the button not waiting for anything", () => {
    const html = prompt();
    expect(byRole(html, "button", "Cancel")).not.toBeNull();
    const wipe = wipeButton(html);
    expect(wipe?.attrs["data-variant"]).toBe("danger");
    expect(wipe?.attrs.type).toBe("submit");
    expect(wipe?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("wears the look's own card, with the danger tone on top", () => {
    const html = prompt();
    expect(hasPart(html, "onboarding-card", "root")).toBe(true);
    expect(html).toContain('data-kind="notice"');
  });

  it("shows a wrong password under the field with its wait, and holds the button back", () => {
    const html = prompt({
      notice: { text: "That password is not right. Try again in 4 seconds.", waitMs: 4_000, tone: "error" },
    });
    expect(html).toContain("That password is not right. Try again in 4 seconds.");
    expect(wipeButton(html)?.attrs["aria-disabled"]).toBe("true");
    // Cancel stays: a wait never traps the person in the prompt.
    expect(byRole(html, "button", "Cancel")?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("lets the person try again once the wait is over, the refusal still named", () => {
    const html = prompt({ notice: { text: "That password is not right.", waitMs: 0, tone: "error" } });
    expect(html).toContain("That password is not right.");
    expect(wipeButton(html)?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("says a refusal that is not the password's in the deadhand's words", () => {
    const html = prompt({
      notice: { text: "The panic shortcut is off. Nothing was wiped.", waitMs: 0, tone: "error" },
    });
    expect(html).toContain("The panic shortcut is off. Nothing was wiped.");
  });

  it("tells a paste over the limit at once, and sends nothing", () => {
    const html = prompt({ password: "x".repeat(1_025) });
    expect(html).toContain("That password is too long.");
    expect(wipeButton(html)?.attrs["aria-disabled"]).toBe("true");
  });

  it("looks busy while the wipe is under way, and takes neither a second press nor a cancel", () => {
    const html = prompt({ pending: true });
    expect(wipeButton(html)?.attrs["aria-busy"]).toBe("true");
    expect(byRole(html, "button", "Cancel")?.attrs["aria-disabled"]).toBe("true");
  });

  it("shows Caps Lock when it is on, and reads the announcement out once", () => {
    expect(prompt({ capsLock: true })).toContain("Caps Lock is on");
    const html = prompt({ announcement: { text: "Wiping this device. Yappers restarts in a moment.", id: 3 } });
    expect(html).toContain('aria-live="polite"');
    expect(html).toContain("Wiping this device. Yappers restarts in a moment.");
  });

  it("speaks Turkish, with none of the English left", () => {
    const html = prompt({}, "tr");
    expect(html).toContain("Bu cihazdaki veriler silinsin mi?");
    expect(html).toContain("Uygulama parolas\u0131");
    expect(wipeButton(html)).not.toBeNull();
    expect(byRole(html, "button", "Vazge\u00e7")).not.toBeNull();
    expect(html).not.toContain("Wipe this device");
    expect(html).not.toContain("Cancel");
  });
});

describe("the lock layer with the panic prompt", () => {
  it("shows the prompt over an open app, which shows nothing of its own", () => {
    expect(render(<LockScreen phase="open" />)).toBe("");
    panicStore.getState().show();
    const html = render(<LockScreen phase="open" />);
    expect(html).toContain("Wipe this device?");
    expect(hasPart(html, "panic", "root")).toBe(true);
    // In the look's frame, like the lock screen.
    expect(html).toContain('data-scope="pre-product"');
  });

  it("takes the place of the lock screen and of the startup prompt, in the same frame", () => {
    panicStore.getState().show();
    for (const phase of ["locked", "sealed"] as const) {
      const html = render(<LockScreen phase={phase} />);
      expect(html).toContain("Wipe this device?");
      expect(html).not.toContain("Yappers is locked");
      expect(html).not.toContain("Welcome back");
      expect(html).toContain('data-role="lock"');
    }
  });

  it("is there before the lock is known, and when it could not be read", () => {
    panicStore.getState().show();
    for (const phase of ["unknown", "failed"] as const) {
      const html = render(<LockScreen phase={phase} />);
      expect(html).toContain("Wipe this device?");
      expect(html).not.toContain('data-part="cover"');
    }
  });

  it("gives the lock screen back once the prompt is gone", () => {
    panicStore.getState().show();
    panicStore.getState().hide();
    expect(render(<LockScreen phase="locked" />)).toContain("Yappers is locked");
    expect(render(<LockScreen phase="open" />)).toBe("");
  });
});
