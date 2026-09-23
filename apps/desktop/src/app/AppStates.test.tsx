import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../i18n/I18nProvider";
import { AppContent } from "./AppStates";

function startupError(code: string) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <AppContent
        state={{ kind: "error", code }}
        onboardingStage={{ kind: "startup_error", code }}
        onRetry={() => {}}
        onRefresh={async () => {}}
      />
    </I18nProvider>,
  );
}

describe("startup schema rejection", () => {
  it("explains preserved data and requires closing Hub instead of offering a false retry", () => {
    const markup = startupError("store_schema_reset_required");
    expect(markup).toContain("Your account and files have been kept.");
    expect(markup).toContain("Quit Hub");
    expect(markup).toContain("store_schema_reset_required");
    expect(markup).not.toContain("<button");
  });

  it("keeps transient startup failures retryable without claiming schema preservation", () => {
    const markup = startupError("backend_unavailable");
    expect(markup).toContain("Backend is not responding.");
    expect(markup).toContain("<button");
    expect(markup).not.toContain("Your account and files have been kept.");
  });
});
