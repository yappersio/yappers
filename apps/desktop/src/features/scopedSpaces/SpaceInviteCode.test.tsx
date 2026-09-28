import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { SpaceShortCode } from "../../bridge/shortCodesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { ShortCodeCard } from "../shortCodes/ShortCodeCard";

import { pickJoinCode } from "./SpaceInviteCode";

const SPACE_ID = "a".repeat(64);
const NOW = 1_700_000_000_000;
const DAY = 86_400_000;

function code(value: string, expiresAtMs: number, inviteOperationId: string | null = null): SpaceShortCode {
  return { code: value, spaceId: SPACE_ID, inviteOperationId, expiresAtMs };
}

describe("pickJoinCode: the join-link code the invite dialog shows", () => {
  it("reuses the live join-link code that lasts longest", () => {
    const soon = code("AAAA-1111", NOW + DAY);
    const later = code("BBBB-2222", NOW + 5 * DAY);
    expect(pickJoinCode([soon, later], NOW)).toBe(later);
  });

  it("skips an invite's code and an expired one, and finds none when that is all there is", () => {
    const invite = code("CCCC-3333", NOW + 6 * DAY, "b".repeat(64));
    const expired = code("DDDD-4444", NOW - 1);
    expect(pickJoinCode([invite, expired], NOW)).toBeNull();
    expect(pickJoinCode([], NOW)).toBeNull();
  });
});

describe("ShortCodeCard in the invite dialog", () => {
  function render(qrSize?: number): string {
    return renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ShortCodeCard
          kind="space"
          code="7K2P-9QXM"
          caption={enCatalog.shortCodes.spaceCodeExpires("Oct 5, 2026, 2:03 PM")}
          qrSize={qrSize}
          actions={<button type="button">{enCatalog.shortCodes.copyLongLink}</button>}
        />
      </I18nProvider>,
    );
  }

  it("shows the code large, Copy code, when it stops working, the long link and a QR", () => {
    const html = render(112);
    expect(html).toContain('data-part="code" translate="no">7K2P-9QXM</p>');
    expect(html).toContain('aria-label="Copy code 7K2P-9QXM"');
    expect(html).toContain("Works until Oct 5, 2026, 2:03 PM");
    expect(html).toContain("Copy long link");
    expect(html).toContain('data-scope="qr-frame"');
    expect(html).toContain('aria-label="QR for 7K2P-9QXM"');
    expect(html).toContain("<svg");
  });

  it("leaves the QR out where the column is narrow", () => {
    expect(render()).not.toContain('data-scope="qr-frame"');
  });
});
