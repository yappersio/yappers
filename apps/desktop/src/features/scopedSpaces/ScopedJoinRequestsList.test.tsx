import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { hasPart, parseMarkup, textContent } from "../../test/markup";

import { ScopedJoinRequestsList } from "./ScopedJoinRequestsList";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

const SPACE = "s".repeat(64);
const REQUESTER = "r".repeat(64);

function entry(overrides: { refusedCount: number; lastRefusedAtMs: number | null }): ScopedQueryEntry {
  return {
    kind: "joinRequests",
    spaceId: SPACE,
    status: "ready",
    requestGeneration: 1,
    errorCode: null,
    requests: [{
      requesterAccountId: REQUESTER,
      linkOperationId: null,
      displayName: "Ada",
      note: null,
      requestedAtMs: 1_737_000_000_000,
    }],
    ...overrides,
  };
}

function draw(value: ScopedQueryEntry, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedJoinRequestsList spaceId={SPACE} entry={value} />
    </I18nProvider>,
  );
}

function refusedText(html: string): string | null {
  const root = parseMarkup(html);
  const find = (node: typeof root): typeof root | null => {
    if (node.tag !== "#text" && node.attrs["data-part"] === "refused") return node;
    for (const child of node.children) {
      const found = find(child);
      if (found !== null) return found;
    }
    return null;
  };
  const node = find(root);
  return node === null ? null : textContent(node);
}

describe("the join requests list", () => {
  it("says once how many requests the full list turned away, with the last one's time", () => {
    const html = draw(entry({ refusedCount: 3, lastRefusedAtMs: 1_737_000_000_000 }));
    expect(hasPart(html, "space-join-requests", "refused")).toBe(true);
    const line = refusedText(html) ?? "";
    expect(line).toContain("3 requests were turned away because the list was full.");
    expect(line).toContain("Last one");
  });

  it("says it in Turkish too", () => {
    const line = refusedText(draw(entry({ refusedCount: 1, lastRefusedAtMs: null }), "tr")) ?? "";
    expect(line).toBe("1 istek liste dolu olduğu için geri çevrildi.");
  });

  it("shows nothing when no request was turned away", () => {
    expect(hasPart(draw(entry({ refusedCount: 0, lastRefusedAtMs: null })), "space-join-requests", "refused"))
      .toBe(false);
  });
});
