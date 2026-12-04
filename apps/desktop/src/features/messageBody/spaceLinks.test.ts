import { describe, expect, it } from "vitest";

import {
  collectAtoms,
  isOnlyAtom,
  plainText,
} from "../../shared/ui/composite/messageMarkup/markupText";

import {
  findSpaceLinkAtoms,
  inviteCardLinks,
  MAX_INVITE_CARDS,
  messageMarkup,
  SPACE_LINK_TAG,
  spaceLinkOf,
  withoutSpaceLinks,
} from "./spaceLinks";

const invite = (letter: string) => `yapinvite1:${letter.repeat(24)}`;
const join = (letter: string) => `yapjoin1:${letter.repeat(24)}`;

/** The link texts `findSpaceLinkAtoms` finds in `text`. */
function found(text: string): string[] {
  return findSpaceLinkAtoms(text).map((atom) => text.slice(atom.start, atom.end));
}

describe("finding Space links in text", () => {
  it("leaves old schemes and prefixes as plain text", () => {
    expect(found(`hubinvite1:${"A".repeat(24)} hubjoin1:${"B".repeat(24)}`)).toEqual([]);
    expect(found(`iroh-hub://spaces/join?link=hubinvite1:${"A".repeat(24)}`)).toEqual([]);
  });

  it("finds an invite link, a join link and the links that wrap one", () => {
    const deep = `yappers://spaces/join?link=${invite("D")}`;
    const shared = `https://yapp.contact/#${join("E")}`;
    const text = `a ${invite("A")} b ${join("B")} c ${deep} d ${shared} e`;
    expect(found(text)).toEqual([invite("A"), join("B"), deep, shared]);
  });

  it("finds a yapp.contact link whole and leaves its punctuation off", () => {
    const shared = `https://yapp.contact/#${invite("F")}`;
    expect(found(`(${shared}), then.`)).toEqual([shared]);
    expect(found(`${shared}**`)).toEqual([shared]);
  });

  it("keeps a link whole whatever marks its letters hold, and leaves the punctuation off", () => {
    const ticket = "yapinvite1:AB_CD-_x__y-9";
    expect(found(`(${ticket}), then ${ticket}.`)).toEqual([ticket, ticket]);
    expect(found(`**${ticket}**`)).toEqual([ticket]);
    expect(found(`see yappers://spaces/join?link=${ticket}.`)).toEqual([
      `yappers://spaces/join?link=${ticket}`,
    ]);
  });

  it("finds no link in a word that merely contains a prefix, or in text that is not a link", () => {
    expect(found(`xyapinvite1:${"A".repeat(20)}`)).toEqual([]);
    expect(found("yapinvite1:")).toEqual([]);
    // Shaped like a link, so it gets a card that says the link is invalid.
    expect(found("yapinvite1:not valid!")).toEqual(["yapinvite1:not"]);
    expect(found("yappers://devices")).toEqual([]);
    expect(found("yappers://spaces/join?link=nonsense")).toEqual([]);
    expect(found("hello there")).toEqual([]);
    expect(found("")).toEqual([]);
  });

  it("does not read more than a bounded number of links, and reads a long text quickly", () => {
    const many = Array.from({ length: 200 }, () => invite("A")).join(" ");
    expect(found(many)).toHaveLength(32);
    const started = Date.now();
    findSpaceLinkAtoms("yapinvite1:".repeat(3_000));
    findSpaceLinkAtoms(`yappers://${"x".repeat(9_000)}`);
    expect(Date.now() - started).toBeLessThan(1_000);
  });

  it("reads thousands of deep-link starts in bounded time, finding none in them", () => {
    // Each start scans towards the next blank: unbounded, that is quadratic in the text.
    const started = Date.now();
    expect(findSpaceLinkAtoms("yappers://".repeat(6_000))).toEqual([]);
    expect(findSpaceLinkAtoms("yappers://spaces/join?link=".repeat(2_000))).toEqual([]);
    expect(Date.now() - started).toBeLessThan(500);
  });

  it("still finds a link after a run of failed candidates, up to the bound", () => {
    const broken = "yapinvite1: ".repeat(60);
    expect(found(`${broken}${invite("A")}`)).toEqual([]);
    const fewer = "yapinvite1: ".repeat(10);
    expect(found(`${fewer}${invite("A")}`)).toEqual([invite("A")]);
  });

  it("does not read past the longest deep link there can be", () => {
    const tooLong = `yappers://spaces/join?link=${invite("A")}${"x".repeat(9_000)}`;
    expect(found(tooLong)).toEqual([]);
  });
});

describe("a message with Space links in it", () => {
  it("parses the link as one atom that no markup can split", () => {
    const document = messageMarkup.parse(`join **${invite("A")}** or ||${join("B")}||`);
    const atoms = collectAtoms(document, SPACE_LINK_TAG);
    // The one in the spoiler is left out: its card would tell what the spoiler hides.
    expect(atoms.map((atom) => atom.text)).toEqual([invite("A")]);
    expect(plainText(document, "?")).toBe(`join ${invite("A")} or ?`);
  });

  it("reads a message that is one link alone, for the card to stand for", () => {
    expect(isOnlyAtom(messageMarkup.parse(invite("A")), SPACE_LINK_TAG)).toBe(true);
    expect(isOnlyAtom(messageMarkup.parse(`  ${join("A")}\n`), SPACE_LINK_TAG)).toBe(true);
    const deepLink = messageMarkup.parse(`yappers://spaces/join?link=${invite("A")}`);
    expect(isOnlyAtom(deepLink, SPACE_LINK_TAG)).toBe(true);
    const shared = messageMarkup.parse(`https://yapp.contact/#${join("A")}`);
    expect(isOnlyAtom(shared, SPACE_LINK_TAG)).toBe(true);
    expect(isOnlyAtom(messageMarkup.parse(`come in ${invite("A")}`), SPACE_LINK_TAG)).toBe(false);
    const two = messageMarkup.parse(`${invite("A")} ${invite("B")}`);
    expect(isOnlyAtom(two, SPACE_LINK_TAG)).toBe(false);
  });

  it("names each link's kind and unwraps a deep link", () => {
    expect(spaceLinkOf({ text: invite("A") })).toEqual({ kind: "invite", link: invite("A") });
    expect(spaceLinkOf({ text: join("B") })).toEqual({ kind: "join", link: join("B") });
    expect(spaceLinkOf({ text: `yappers://spaces/join?link=${join("C")}` })).toEqual({
      kind: "join",
      link: join("C"),
    });
    expect(spaceLinkOf({ text: "yapinvite1:" })).toBeNull();
  });
});

describe("a preview of a message with a Space link", () => {
  it("replaces raw and wrapped links with the words, never the code", () => {
    const text = `come in ${invite("A")} or ${join("B")}`;
    expect(withoutSpaceLinks(text, "Invite link")).toBe("come in Invite link or Invite link");
    expect(withoutSpaceLinks(`see yappers://spaces/join?link=${invite("C")} now`, "Invite link"))
      .toBe("see Invite link now");
    expect(withoutSpaceLinks(`see https://yapp.contact/#${join("D")} now`, "Invite link"))
      .toBe("see Invite link now");
    expect(withoutSpaceLinks("nothing to hide", "Invite link")).toBe("nothing to hide");
  });
});

describe("the cards of a message", () => {
  it("gives each link one card, in order", () => {
    const document = messageMarkup.parse(
      `${invite("A")} and ${join("B")} and ${invite("A")} again`,
    );
    expect(inviteCardLinks(document)).toEqual([
      { kind: "invite", link: invite("A") },
      { kind: "join", link: join("B") },
    ]);
  });

  it("gives a deep link and the raw link inside it one card between them", () => {
    const document = messageMarkup.parse(
      `yappers://spaces/join?link=${invite("A")} ${invite("A")}`,
    );
    expect(inviteCardLinks(document)).toEqual([{ kind: "invite", link: invite("A") }]);
  });

  it("gives a yapp.contact link one card carrying the raw code", () => {
    const document = messageMarkup.parse(`https://yapp.contact/#${join("C")}`);
    expect(inviteCardLinks(document)).toEqual([{ kind: "join", link: join("C") }]);
  });

  it("gives a Space code's yapp.contact/space link a card that joins by the code", () => {
    const text = "join us: https://yapp.contact/space#4XH2K-9MQ7R. or yapp.contact/space#4xh2k9mq7r";
    expect(found(text)).toEqual(["https://yapp.contact/space#4XH2K-9MQ7R", "yapp.contact/space#4xh2k9mq7r"]);
    // Both spell the same code: one card.
    expect(inviteCardLinks(messageMarkup.parse(text))).toEqual([{ kind: "code", link: "4XH2K-9MQ7R" }]);
    expect(found("https://yapp.contact/#4XH2K-9MQ7R")).toEqual([]);
  });

  it(`gives at most ${MAX_INVITE_CARDS} cards to a message`, () => {
    const links = ["A", "B", "C", "D", "E"].map(invite);
    expect(inviteCardLinks(messageMarkup.parse(links.join(" ")))).toHaveLength(MAX_INVITE_CARDS);
  });

  it("gives no card to a link in code or in a spoiler", () => {
    expect(inviteCardLinks(messageMarkup.parse(`\`${invite("A")}\``))).toEqual([]);
    const fenced = messageMarkup.parse(["```", invite("A"), "```"].join("\n"));
    expect(inviteCardLinks(fenced)).toEqual([]);
    expect(inviteCardLinks(messageMarkup.parse(`||${invite("A")}||`))).toEqual([]);
  });
});
