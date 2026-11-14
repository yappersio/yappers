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
  it("offers Recover data beside Start fresh and Retry for an unreadable database", () => {
    const markup = startupError("store_io_failed");
    expect(markup).toContain("Recover data");
    expect(markup).toContain("Start fresh");
    expect(markup).toContain("Retry");
    expect(markup).toContain("We will set the damaged data aside");
    expect(markup).toContain("Nothing is deleted.");
  });

  it("offers Recover data on every failure that can move the data aside", () => {
    for (const code of [
      "store_schema_reset_required",
      "store_io_failed",
      "store_corrupt",
      "pairing_journal_failed",
      "store_open_failed",
      "store_version_unreadable",
      "keystore_unavailable_persistent",
    ]) {
      const markup = startupError(code);
      expect(markup, code).toContain("Recover data");
      expect(markup, code).toContain("Start fresh");
      expect(markup, code).toContain("set the damaged data aside");
      expect(markup, code).toContain("Nothing is deleted.");
    }
  });

  it("never offers Recover data where the data cannot be moved aside", () => {
    for (const code of [
      "store_unavailable",
      "store_busy",
      "store_disk_full",
      "keystore_unavailable",
      "deadhand_wipe_unfinished",
    ]) {
      expect(startupError(code), code).not.toContain("Recover data");
    }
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

  it("keeps a keystore refusal retry-only", () => {
    const markup = startupError("keystore_unavailable");
    expect(markup).toContain("Unlock your keychain");
    expect(markup).toContain("Retry");
    expect(markup).not.toContain('data-variant="danger"');
  });

  it("offers a persistent keystore refusal a fresh start after its warning", () => {
    const markup = startupError("keystore_unavailable_persistent");
    expect(markup).toContain("Your keychain keeps refusing");
    expect(markup).toContain("refused several times");
    expect(markup).toContain("Start fresh");
    expect(markup).toContain('data-variant="danger"');
  });

  it("sends an unreadable version to an update first, with Start fresh still available", () => {
    const markup = startupError("store_version_unreadable");
    expect(markup).toContain("Update Yappers first");
    expect(markup).toContain("moves the data aside; nothing is deleted");
    expect(markup).toContain('data-variant="danger"');
  });

  it("offers Recover data as a secondary action for data a newer app wrote", () => {
    const markup = startupError("store_needs_newer_app");
    expect(markup).toContain("Update Yappers first");
    expect(markup).toContain("Recover data");
    expect(markup).toContain('data-variant="secondary"');
    expect(markup).toContain("Retry");
    expect(markup).not.toContain("Start fresh");
    expect(markup).not.toContain('data-variant="danger"');
  });

  it("keeps a held data folder and a full disk retry-only", () => {
    const busy = startupError("store_busy");
    expect(busy).toContain("Another program is using your data");
    expect(busy).toContain("Retry");
    expect(busy).not.toContain('data-variant="danger"');
    const full = startupError("store_disk_full");
    expect(full).toContain("The disk is full");
    expect(full).toContain("Retry");
    expect(full).not.toContain('data-variant="danger"');
  });

  it("keeps an unfinished wipe retry-only", () => {
    const markup = startupError("deadhand_wipe_unfinished");
    expect(markup).toContain("Finish cleanup first");
    expect(markup).toContain("Retry");
    expect(markup).not.toContain('data-variant="danger"');
  });

  it("explains a fresh start that could not run or move the folder", () => {
    expect(startupError("startup_fresh_start_unavailable")).toContain("Start fresh isn&#x27;t available");
    expect(startupError("startup_fresh_start_failed")).toContain("Your data wasn&#x27;t moved");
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
