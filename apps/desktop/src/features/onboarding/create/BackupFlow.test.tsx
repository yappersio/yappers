import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole, describedBy } from "../../../test/markup";
import { BackupFlow, BackupVerify } from "./BackupFlow";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

const ONBOARDING_SKIN = readFileSync(
  new URL("../../../styles/skins/onboarding.css", import.meta.url),
  "utf8",
);

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const WORDS =
  "abandon ability able about above absent absorb abstract absurd abuse access accident";

function render(node: ReactNode): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      {node}
    </I18nProvider>,
  );
}

describe("backup reveal", () => {
  it("shows the words as plain text in a numbered list and renders no input", () => {
    const html = render(
      <BackupFlow words={WORDS} verificationPositions={[1, 5, 9]} onComplete={async () => null} />,
    );
    expect(html).not.toContain("<input");
    expect(html).toMatch(/<ol[^>]*data-part="word-grid"[^>]*aria-label="Recovery words"/);
    expect(html.match(/data-part="word-cell"/g)).toHaveLength(12);
    for (const word of WORDS.split(" ")) expect(html).toContain(`>${word}</span>`);
    expect(html).toContain("Anyone with these words can take over your account");
    expect(html).toContain("I\u2019ve written them down");
  });

  it("offers Copy and Save in the action row, and keeps a line for what they came to (test round 1, J)", () => {
    const html = render(
      <BackupFlow words={WORDS} verificationPositions={[1, 5, 9]} onComplete={async () => null} />,
    );
    expect(byRole(html, "button", "Copy the recovery words")).not.toBeNull();
    expect(byRole(html, "button", "Save the recovery words to a file")).not.toBeNull();
    // The row: Hide words, Copy, Save, and the primary action last.
    const order = ["Hide words", "Copy the recovery words", "Save the recovery words to a file"].map((name) =>
      html.indexOf(name),
    );
    const done = html.indexOf("I\u{2019}ve written them down");
    expect(order[0]).toBeGreaterThan(-1);
    expect(order[1]).toBeGreaterThan(order[0]);
    expect(order[2]).toBeGreaterThan(order[1]);
    expect(done).toBeGreaterThan(order[2]);
    // Their result has the card's reserved feedback area, two lines of it.
    expect(html).toMatch(/data-part="feedback"[^>]*data-lines="2"/u);
    expect(html).toContain('data-scope="recovery-words"');
  });

  it("keeps the words selectable and the numbers out of a selection (test round 1, J)", () => {
    const rule = (selector: string): string => {
      const at = ONBOARDING_SKIN.indexOf(selector);
      expect(at, `no rule for ${selector}`).toBeGreaterThanOrEqual(0);
      return ONBOARDING_SKIN.slice(at, ONBOARDING_SKIN.indexOf("}", at));
    };
    expect(rule('[data-scope="onboarding"][data-part="word-grid"] {')).toContain("user-select: text;");
    expect(rule('[data-scope="onboarding"][data-part="word-index"] {')).toContain("user-select: none;");
  });

  it("offers Hide as a toggle button", () => {
    const html = render(
      <BackupFlow words={WORDS} verificationPositions={[1, 5, 9]} onComplete={async () => null} />,
    );
    expect(html).toMatch(/<button[^>]*aria-pressed="false"[^>]*>/);
    expect(html).toContain("Hide words");
  });
});

describe("backup check", () => {
  it("asks for the three positions in hidden secret fields", () => {
    const html = render(
      <BackupVerify
        phrase={WORDS.split(" ")}
        positions={[1, 5, 9]}
        onComplete={async () => null}
        onBack={() => {}}
      />,
    );
    const inputs = html.match(/<input[^>]*>/g) ?? [];
    expect(inputs).toHaveLength(3);
    for (const input of inputs) expect(input).toContain('type="password"');
    expect(html).toContain("Word 2");
    expect(html).toContain("Word 6");
    expect(html).toContain("Word 10");
    expect(html).toMatch(/<form noValidate=""/);
    expect(html).toContain("Back to the words");
  });

  it("gives each field its placeholder and describes all three by the one help line", () => {
    const html = render(
      <BackupVerify
        phrase={WORDS.split(" ")}
        positions={[1, 5, 9]}
        onComplete={async () => null}
        onBack={() => {}}
      />,
    );
    for (const input of html.match(/<input[^>]*>/g) ?? []) {
      expect(input).toContain('placeholder="Type the word"');
      expect(input).not.toContain("aria-invalid");
    }
    for (const label of ["Word 2", "Word 6", "Word 10"]) {
      expect(describedBy(html, "textbox", label)).toBe(
        "Type each word exactly as it appears on your list.",
      );
    }
    expect(html).not.toContain('role="alert"');
  });
});
