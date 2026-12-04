import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { SpaceShortCode } from "../../bridge/shortCodesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { deCatalog } from "../../i18n/catalogs/de";
import { enCatalog } from "../../i18n/catalogs/en";
import { esCatalog } from "../../i18n/catalogs/es";
import { frCatalog } from "../../i18n/catalogs/fr";
import { ptBrCatalog } from "../../i18n/catalogs/pt-BR";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { LocalePreference } from "../../i18n/localePreference";
import { byRole, parseMarkup, textContent } from "../../test/markup";

import {
  lifetimeChange,
  newShortCodeRequest,
  SpaceCodeForms,
  SpaceCodeLifetimeSelect,
  sharedCodeText,
} from "./SpaceCodeForms";
import { InviteCodeView } from "./SpaceInviteCode";

const SPACE_ID = "a".repeat(64);
const LOOKUP = "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4";
const SHORT = "7K2P9-QXMAB";
const text = enCatalog.inviteFlow.share;

function code(overrides: Partial<SpaceShortCode> = {}): SpaceShortCode {
  return {
    code: LOOKUP,
    spaceId: SPACE_ID,
    inviteOperationId: null,
    expiresAtMs: null,
    shortCode: SHORT,
    shortCodeLifetime: "week",
    shortCodeExpiresAtMs: Date.now() + 7 * 86_400_000,
    ...overrides,
  };
}

function render(node: React.ReactNode, language: LocalePreference = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={language} systemLanguages={[language]}>
      {node}
    </I18nProvider>,
  );
}

function forms(shared: SpaceShortCode, approval: boolean | null = true, language: LocalePreference = "en"): string {
  return render(<SpaceCodeForms code={shared} approval={approval} onChanged={() => undefined} />, language);
}

describe("SpaceCodeForms: every form a Space code is shared in", () => {
  it("shows the short code, the YAPPERS code and the yapp.contact/space link by the short code, each copyable", () => {
    const html = forms(code());
    expect(html).toContain(`>${SHORT}<`);
    expect(html).toContain(`>${LOOKUP}<`);
    expect(html).toContain(`https://yapp.contact/space#${SHORT}`);
    expect(byRole(html, "button", `Copy ${text.shortCodeLabel}`)).not.toBeNull();
    expect(byRole(html, "button", `Copy ${text.lookupCodeLabel}`)).not.toBeNull();
    expect(byRole(html, "button", `Copy link ${text.shareLinkLabel}`)).not.toBeNull();
  });

  it("with the full link in the invite dialog, all four forms show", () => {
    const html = render(
      <InviteCodeView
        code={SHORT}
        works="Works until you revoke it."
        uses="Anyone with the code can ask to join."
        copyState="idle"
        problem={null}
        linkOpen
        link={{ phase: "ready", text: "yapjoin1:FULL" }}
        forms={<SpaceCodeForms code={code()} approval onChanged={() => undefined} />}
        onCopy={() => undefined}
        onRevoke={() => undefined}
        onLinkOpenChange={() => undefined}
        onLinkRetry={() => undefined}
      />,
    );
    expect(html).toContain(`>${SHORT}<`);
    expect(html).toContain(`>${LOOKUP}<`);
    expect(html).toContain(`https://yapp.contact/space#${SHORT}`);
    expect(html).toContain("https://yapp.contact/space#yapjoin1:FULL");
    expect(html).toContain(`aria-label="QR for ${SHORT}"`);
  });

  it("links by the YAPPERS code once the short code ended, and offers a new short code", () => {
    const ended = code({ shortCode: null, shortCodeExpiresAtMs: null, shortCodeLifetime: "day" });
    expect(sharedCodeText(ended)).toBe(LOOKUP);
    const html = forms(ended);
    expect(html).toContain("https://yapp.contact/space#AAAQEAYEAUDAOCAJBIFQYDIOB4");
    expect(textContent(parseMarkup(html))).toContain(text.shortEnded);
    expect(byRole(html, "button", text.newShortCode)).not.toBeNull();
    expect(byRole(html, "button", text.rotate)).toBeNull();
  });

  it("offers Rotate code while a short code lives", () => {
    expect(byRole(forms(code()), "button", text.rotate)).not.toBeNull();
  });

  it("has the lifetime picker, a week by default, with no warning", () => {
    const html = forms(code({ shortCodeLifetime: null }));
    expect(html).toContain(text.lifetimeLabel);
    expect(html).toContain(text.lifetime("week"));
    expect(html).not.toContain(text.neverWarning);
  });
});

describe("the never warning", () => {
  it("shows beside a code that never expires, with its (?)", () => {
    const html = forms(code({ shortCodeLifetime: "never", shortCodeExpiresAtMs: null }), true);
    expect(html).toContain(text.neverWarning);
    expect(byRole(html, "button", text.neverTipLabel)).not.toBeNull();
    expect(html).not.toContain(text.approvalHint);
  });

  it("adds the hint to turn on join approval when the Space has none", () => {
    const html = render(<SpaceCodeLifetimeSelect value="never" approval={false} onChange={() => undefined} />);
    expect(html).toContain(text.neverWarning);
    expect(html).toContain(text.approvalHint);
    // Not known here: no hint.
    const unknown = render(<SpaceCodeLifetimeSelect value="never" approval={null} onChange={() => undefined} />);
    expect(unknown).not.toContain(text.approvalHint);
  });

  it("reads in all six languages", () => {
    const catalogs = [enCatalog, trCatalog, deCatalog, esCatalog, frCatalog, ptBrCatalog];
    const warnings = new Set(catalogs.map((catalog) => catalog.inviteFlow.share.neverWarning));
    expect(warnings.size).toBe(6);
    for (const catalog of catalogs) {
      const share = catalog.inviteFlow.share;
      expect(share.neverTip.length).toBeGreaterThan(share.neverWarning.length);
      expect(share.approvalHint).not.toBe("");
      expect(new Set(["day", "week", "month", "never"].map((l) => share.lifetime(l as "day"))).size).toBe(4);
    }
    const tr = forms(code({ shortCodeLifetime: "never", shortCodeExpiresAtMs: null }), false, "tr");
    expect(tr).toContain(trCatalog.inviteFlow.share.neverWarning);
    expect(byRole(tr, "button", trCatalog.inviteFlow.share.rotate)).not.toBeNull();
  });
});

describe("a new short code", () => {
  it("asks first, in the danger tone, before Rotate code or a new lifetime replaces a live code", async () => {
    const run = vi.fn(async () => null);
    const rotate = newShortCodeRequest(text, "rotate", run);
    expect(rotate.tone).toBe("danger");
    expect(rotate.title).toBe(text.rotateTitle);
    expect(rotate.confirmLabel).toBe(text.rotateConfirm);
    expect(rotate.description).toContain("YAPPERS");
    expect(run).not.toHaveBeenCalled();
    await expect(rotate.action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
    expect(run).toHaveBeenCalledTimes(1);

    const failed = newShortCodeRequest(text, "lifetime", async () => "The network is unavailable right now.");
    expect(failed.title).toBe(text.lifetimeTitle);
    await expect(failed.action?.(new AbortController().signal)).resolves.toEqual({
      ok: false,
      message: "The network is unavailable right now.",
    });
  });

  it("is made at once when no short code lives, and not at all for the same lifetime", () => {
    expect(lifetimeChange(code(), "week")).toBe("none");
    expect(lifetimeChange(code(), "never")).toBe("confirm");
    expect(lifetimeChange(code({ shortCodeLifetime: null }), "week")).toBe("none");
    expect(lifetimeChange(code({ shortCode: null }), "week")).toBe("now");
  });
});
