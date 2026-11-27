import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedAutoMod } from "../../bridge/scopedAutoModBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import {
  ScopedAutoModEditorView,
  type AutoModEditorViewProps,
} from "./ScopedAutoModEditor";
import { ruleOf } from "./autoModModel";

type Locale = "en" | "tr";

const ROLE = "a".repeat(64);

const AUTOMOD: ScopedAutoMod = {
  linkMode: "allow",
  linkAction: "block",
  linkExemptRole: null,
  linkDomains: ["example.com", "example.org"],
  mentionLimit: 5,
  mentionAction: "hold",
  repeatCount: 3,
  repeatWindowSeconds: 30,
  rateCount: 7,
  exemptRoles: [ROLE],
  canModerate: true,
};

function render(
  overrides: Partial<AutoModEditorViewProps> = {},
  locale: Locale = "en",
): string {
  const props: AutoModEditorViewProps = {
    state: "ready",
    errorCode: null,
    saved: AUTOMOD,
    draft: ruleOf(AUTOMOD),
    domainInput: "",
    domainProblemLine: null,
    changedElsewhere: false,
    saving: false,
    outcome: null,
    roles: [{ roleId: ROLE, name: "Trusted" }],
    onDomainInput: () => undefined,
    onAddDomain: () => undefined,
    onRemoveDomain: () => undefined,
    onMode: () => undefined,
    onLinkAction: () => undefined,
    onLinkExemptRole: () => undefined,
    onMentionLimit: () => undefined,
    onMentionAction: () => undefined,
    onRepeatCount: () => undefined,
    onRepeatWindow: () => undefined,
    onRateCount: () => undefined,
    onExemptRole: () => undefined,
    onSave: () => undefined,
    onRevert: () => undefined,
    onReload: () => undefined,
    onRetry: () => undefined,
    ...overrides,
  };
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedAutoModEditorView {...props} />
    </I18nProvider>,
  );
}

describe("the AutoMod editor, before and beside its rule", () => {
  it("shows skeletons while the rule is read, named for assistive technology", () => {
    const html = render({ state: "loading" });
    expect(byRole(html, "status", "Loading AutoMod")).not.toBeNull();
    expect(byRole(html, "button", "Save AutoMod")).toBeNull();
  });

  it("says the read failed in words, with a retry", () => {
    const html = render({ state: "error", errorCode: "scoped_storage_unavailable" });
    expect(html).toContain("Couldn&#x27;t load AutoMod");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
  });

  it("offers nothing to change without the permission, and says which one it needs", () => {
    const html = render({ saved: { ...AUTOMOD, canModerate: false } });
    expect(html).toContain("Changing AutoMod needs the Moderate messages permission.");
    expect(byRole(html, "button", "Save AutoMod")).toBeNull();
  });
});

describe("the AutoMod editor with a rule", () => {
  it("shows every rule, its domain chips and the exempt role", () => {
    const html = render();
    for (const title of ["Links", "Mentions", "Repeated text", "Message rate", "Exemptions"]) {
      expect(html).toContain(title);
    }
    expect(html).toContain("example.com");
    expect(byRole(html, "button", "Remove example.com")).not.toBeNull();
    expect(html).toContain("Trusted");
    expect(byRole(html, "button", "Save AutoMod")).not.toBeNull();
  });

  it("warns that another moderator saved, and offers a reload", () => {
    const html = render({ changedElsewhere: true });
    expect(html).toContain("AutoMod changed elsewhere");
    expect(byRole(html, "button", "Reload")).not.toBeNull();
  });

  it("speaks Turkish in the Turkish catalog", () => {
    const html = render({}, "tr");
    expect(html).toContain("Bağlantılar");
    expect(html).toContain("AutoMod&#x27;u kaydet");
  });
});
