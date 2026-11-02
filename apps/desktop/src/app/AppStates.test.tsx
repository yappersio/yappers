import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { LoadState } from "../state/canonical/canonicalStore";
import type { OnboardingStage } from "../features/onboarding/model/deriveStage";
import { I18nProvider } from "../i18n/I18nProvider";
import { AppContent } from "./AppStates";

function render(state: LoadState, onboardingStage: OnboardingStage): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <AppContent state={state} onboardingStage={onboardingStage} onRetry={() => {}} onRefresh={async () => {}} />
    </I18nProvider>,
  );
}

function startupError(code: string): string {
  return render({ kind: "error", code }, { kind: "startup_error", code });
}

describe("startup schema rejection", () => {
  it("offers Start fresh as well as Retry for an unreadable database", () => {
    const markup = startupError("store_io_failed");
    expect(markup).toContain("Start fresh");
    expect(markup).toContain("Retry");
  });
  it("offers to start fresh with the data kept aside instead of a false retry", () => {
    const markup = startupError("store_schema_reset_required");
    expect(markup).toContain("Unsupported data version");
    expect(markup).toContain("Starting fresh keeps it in a renamed folder.");
    expect(markup).toContain("store_schema_reset_required");
    expect(markup).toContain("Start fresh");
    expect(markup).not.toContain("Retry");
  });

  it("keeps transient startup failures retryable without claiming schema preservation", () => {
    const markup = startupError("backend_unavailable");
    expect(markup).toContain("Yappers isn\u2019t responding");
    expect(markup).toContain("Yappers isn&#x27;t responding.");
    expect(markup).toMatch(/<button[^>]*data-variant="primary"/);
    expect(markup).toContain("Retry");
    expect(markup).not.toContain("Starting fresh keeps it in a renamed folder.");
  });

  it("names an unreadable store by its own title and keeps Retry", () => {
    const markup = startupError("store_unavailable");
    expect(markup).toContain("Local data could not be read");
    expect(markup).toContain("<button");
  });
});

describe("startup loading", () => {
  it("shows nothing but a busy status until the delay passes", () => {
    const markup = render({ kind: "loading" }, { kind: "startup_loading" });
    expect(markup).toContain('role="status"');
    expect(markup).toContain('aria-busy="true"');
    expect(markup).not.toContain("data-shown");
    expect(markup).not.toContain("Opening Yappers");
    expect(markup).not.toContain('data-scope="onboarding-card"');
  });
});
