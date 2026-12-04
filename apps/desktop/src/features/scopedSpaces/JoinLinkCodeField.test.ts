import { describe, expect, it, vi } from "vitest";

import { spaceJoinLinkCode } from "../../bridge/shortCodesBridge";

import { joinLinkShareText } from "./JoinLinkCodeField";

vi.mock("../../bridge/shortCodesBridge", () => ({
  spaceJoinLinkCode: vi.fn(),
}));

const SPACE = "a".repeat(64);
const LINK = "b".repeat(64);
const BODY = "AAAQEAYEAUDAOCAJBIFQYDIOB4";

describe("the text a join link is shared by", () => {
  it("wraps the code's 26-character body in the yapp.contact link", async () => {
    vi.mocked(spaceJoinLinkCode).mockResolvedValue({
      code: `YAPPERS:${BODY}`,
      spaceId: SPACE,
      inviteOperationId: null,
      expiresAtMs: null,
      shortCode: null,
      shortCodeLifetime: "week",
      shortCodeExpiresAtMs: null,
    });
    await expect(joinLinkShareText(SPACE, LINK, async () => "yapjoin1:long"))
      .resolves.toBe(`https://yapp.contact/space#${BODY}`);
  });

  it("shares the short code's link while one lives", async () => {
    vi.mocked(spaceJoinLinkCode).mockResolvedValue({
      code: `YAPPERS:${BODY}`,
      spaceId: SPACE,
      inviteOperationId: null,
      expiresAtMs: null,
      shortCode: "AB3DE-FGH7K",
      shortCodeLifetime: "never",
      shortCodeExpiresAtMs: null,
    });
    await expect(joinLinkShareText(SPACE, LINK, async () => "yapjoin1:long"))
      .resolves.toBe("https://yapp.contact/space#AB3DE-FGH7K");
  });

  it("falls back to the long link when no code can be made", async () => {
    vi.mocked(spaceJoinLinkCode).mockRejectedValue({ code: "code_unreachable" });
    await expect(joinLinkShareText(SPACE, LINK, async () => "yapjoin1:long"))
      .resolves.toBe("https://yapp.contact/space#yapjoin1:long");
    await expect(joinLinkShareText(SPACE, LINK, async () => null)).resolves.toBeNull();
  });
});
