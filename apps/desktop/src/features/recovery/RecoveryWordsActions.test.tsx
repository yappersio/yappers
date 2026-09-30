import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole, hasPart } from "../../test/markup";
import {
  RecoveryWordsButtons,
  RecoveryWordsStatus,
  useRecoveryWordsActions,
  type RecoveryWordsActions,
} from "./RecoveryWordsActions";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

// A made-up phrase: nothing may put it in the markup, and assertions answer true or false.
const WORDS = "one two three four five six seven eight nine ten eleven twelve";

function wrap(node: React.ReactNode, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {node}
    </I18nProvider>,
  );
}

/** A screen as the onboarding card is: the hook once, the buttons and the status placed by it. */
function Screen() {
  const recovery = useRecoveryWordsActions(WORDS);
  return (
    <>
      <div data-testid="actions">
        <RecoveryWordsButtons actions={recovery} />
      </div>
      <RecoveryWordsStatus actions={recovery} />
    </>
  );
}

function actions(overrides: Partial<RecoveryWordsActions> = {}): RecoveryWordsActions {
  return {
    copyState: "idle",
    saveState: "idle",
    status: null,
    copy: () => undefined,
    save: () => undefined,
    ...overrides,
  };
}

describe("Copy and Save for the recovery words (test round 1, J)", () => {
  it("offers Copy and Save as two buttons with names that say what they do", () => {
    const html = wrap(<Screen />);
    const copy = byRole(html, "button", "Copy the recovery words");
    const save = byRole(html, "button", "Save the recovery words to a file");
    expect(copy).not.toBeNull();
    expect(save).not.toBeNull();
    expect(html).toContain(">Copy<");
    expect(html).toContain(">Save<");
    expect(copy?.attrs["data-state"]).toBe("idle");
    expect(save?.attrs["data-state"]).toBe("idle");
  });

  it("shows the state of each button, one at a time", () => {
    const html = wrap(<RecoveryWordsButtons actions={actions({ saveState: "busy" })} />);
    expect(byRole(html, "button", "Save the recovery words to a file")?.attrs["data-state"]).toBe("busy");
    expect(byRole(html, "button", "Copy the recovery words")?.attrs["data-state"]).toBe("idle");
    const copied = wrap(<RecoveryWordsButtons actions={actions({ copyState: "done" })} />);
    expect(copied).toContain("Copied");
    expect(byRole(copied, "button", "Copy the recovery words")?.attrs["data-state"]).toBe("done");
  });

  it("holds one status line and says nothing in it at rest", () => {
    const html = wrap(<Screen />);
    expect(hasPart(html, "recovery-words", "status")).toBe(true);
    expect(countRole(html, "status")).toBe(1);
    expect(byRole(html, "status")?.children).toHaveLength(0);
    expect(countRole(html, "alert")).toBe(0);
  });

  it("says a copy went through, with the note about the clipboard, as a polite status", () => {
    const html = wrap(
      <RecoveryWordsStatus
        actions={actions({
          status: { tone: "success", text: "Copied. The words leave your clipboard after 60 seconds." },
        })}
      />,
    );
    expect(byRole(html, "status")?.children.length).toBeGreaterThan(0);
    expect(html).toContain("The words leave your clipboard after 60 seconds.");
    expect(html).toContain('data-tone="success"');
    expect(countRole(html, "alert")).toBe(0);
  });

  it("says a failure as an alert, and leaves the polite status empty", () => {
    const html = wrap(
      <RecoveryWordsStatus
        actions={actions({ status: { tone: "error", text: "Couldn't write the file." } })}
      />,
    );
    expect(byRole(html, "alert")?.children.length).toBeGreaterThan(0);
    expect(html).toContain("Couldn&#x27;t write the file.");
    expect(html).toContain('data-tone="error"');
    expect(byRole(html, "status")?.children).toHaveLength(0);
  });

  it("puts none of the words in the markup", () => {
    const html = wrap(<Screen />);
    for (const word of WORDS.split(" ")) {
      // "one" and "ten" occur inside other words of the page; the longer words cannot.
      if (word.length >= 5) expect(html.includes(`>${word}<`) || html.includes(`"${word}"`)).toBe(false);
    }
    expect(html.includes(WORDS)).toBe(false);
  });

  it("speaks Turkish", () => {
    const html = wrap(<Screen />, "tr");
    expect(byRole(html, "button", "Kurtarma kelimelerini kopyala")).not.toBeNull();
    expect(byRole(html, "button", "Kurtarma kelimelerini dosyaya kaydet")).not.toBeNull();
    expect(html).toContain(">Kopyala<");
    expect(html).toContain(">Kaydet<");
  });
});
