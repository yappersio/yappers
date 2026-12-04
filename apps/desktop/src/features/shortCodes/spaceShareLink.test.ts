import { describe, expect, it } from "vitest";

import { joinPreviewInput } from "../scopedSpaces/scopedJoinPreview";
import { isSpaceShareLink, parseInviteInput, shareCodeFromLink, spaceShareLinkFor } from "./shortCode";

const BODY = "TGNFCE2KQSKDO7UTNMP23SIEUM";
const LOOKUP = `YAPPERS:${BODY}`;

describe("a Space code's yapp.contact/space link", () => {
  it("rides in the /space page's fragment, the lookup body without its prefix", () => {
    expect(spaceShareLinkFor(LOOKUP)).toBe(`https://yapp.contact/space#${BODY}`);
    expect(spaceShareLinkFor("7K2P9-QXMAB")).toBe("https://yapp.contact/space#7K2P9-QXMAB");
    expect(spaceShareLinkFor("yapjoin1:AbC")).toBe("https://yapp.contact/space#yapjoin1:AbC");
  });

  it("is told apart from a friend link", () => {
    expect(isSpaceShareLink(`https://yapp.contact/space#${BODY}`)).toBe(true);
    expect(isSpaceShareLink(` yapp.contact/space/#${BODY} `)).toBe(true);
    expect(isSpaceShareLink(`https://yapp.contact/#${BODY}`)).toBe(false);
  });

  it("gives back its code in both forms, with or without a trailing slash", () => {
    expect(shareCodeFromLink(`https://yapp.contact/space#${BODY}`)).toBe(BODY);
    expect(shareCodeFromLink(`https://yapp.contact/space/#${LOOKUP}`)).toBe(LOOKUP);
    expect(shareCodeFromLink("https://yapp.contact/space#7K2P9-QXMAB")).toBe("7K2P9-QXMAB");
    expect(shareCodeFromLink(`https://yapp.contact/spaces#${BODY}`)).toBeNull();
  });

  it("pasted into Join a Space, reads as the code it carries", () => {
    expect(parseInviteInput(`https://yapp.contact/space#${BODY}`)).toEqual({ kind: "code", code: LOOKUP });
    expect(joinPreviewInput(`https://yapp.contact/space#${LOOKUP}`)).toBe(LOOKUP);
    expect(joinPreviewInput("https://yapp.contact/space#7k2p9qxmab")).toBe("7K2P9-QXMAB");
  });
});
