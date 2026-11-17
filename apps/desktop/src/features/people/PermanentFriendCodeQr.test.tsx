import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";

import { PermanentFriendCodeQr } from "./PermanentFriendCodeQr";

vi.mock("./friendCodeStore", () => ({
  loadPermanentFriendCode: vi.fn(),
  rotatePermanentCode: vi.fn(),
  usePermanentFriendCode: () => ({
    accountId: "a".repeat(64),
    phase: "ready",
    code: "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4",
  }),
}));

vi.mock("../../shared/ui/primitive/HubQrFrame", () => ({
  HubQrFrame: ({ value }: { value: string }) => <span data-qr={value} />,
}));

const ACCOUNT = "a".repeat(64);
const BODY = "AAAQEAYEAUDAOCAJBIFQYDIOB4";

describe("the permanent friend code's QR and link", () => {
  it("encodes and copies the yapp.contact link, not the raw code", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <PermanentFriendCodeQr accountId={ACCOUNT} />
      </I18nProvider>,
    );
    const link = `https://yapp.contact/#${BODY}`;
    expect(html).toContain(`data-qr="${link}"`);
    expect(html).toContain(link);
    expect(html).toContain("Copy link");
    expect(html).not.toContain(`YAPPERS:${BODY}`);
  });
});
