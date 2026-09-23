import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../../i18n/I18nProvider";
import { PairingFlow } from "./PairingFlow";

describe("interrupted pairing", () => {
  for (const discard_started of [false, true]) {
    it(`offers only discard with prior cleanup ${discard_started}`, () => {
      const html = renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}><PairingFlow
        pairing={{ session_id: "orphan", state: "discard_required", discard_started, reason: "interrupted" }}
        pending={false} error={null} onCancel={() => {}} onRetry={() => {}} onResume={() => {}}
      /></I18nProvider>);
      expect(html.match(/<button/g)).toHaveLength(1);
      expect(html).toContain(discard_started ? "Retry cleanup" : "Discard pairing");
      expect(html).not.toMatch(/button-spinner|pairing-orbs|pairing-beam|Resume/);
    });
  }
  it("cancelling offers no action before backend completion", () => {
    const html = renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}><PairingFlow
      pairing={{ session_id: "orphan", state: "cancelling" }} pending={false} error={null}
      onCancel={() => {}} onRetry={() => {}} onResume={() => {}}
    /></I18nProvider>);
    expect(html).not.toContain("<button");
    expect(html).toContain("Cancelling pairing");
  });
});
