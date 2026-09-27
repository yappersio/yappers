import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { BackupFlow, BackupVerify } from "./BackupFlow";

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
});
