import { describe, expect, it } from "vitest";

import type { SpaceShortCode } from "../../bridge/shortCodesBridge";

import {
  EMPTY_PERSON_CODE_BOOK,
  parsePersonCodeBook,
  pruneRecordedPersonCodes,
  serializePersonCodeBook,
} from "./personCodes";

const SPACE = "1".repeat(64);
const OTHER_SPACE = "2".repeat(64);
const AIKO = "a".repeat(64);
const KENJI = "b".repeat(64);
const NOW = 1_700_000_000_000;
const DAY = 86_400_000;

/** The nth invite's operation id. */
function operation(n: number): string {
  return n.toString(16).padStart(64, "0");
}

function code(
  value: string,
  expiresAtMs: number,
  invite: number | null = 1,
  spaceId = SPACE,
): SpaceShortCode {
  return {
    code: value,
    spaceId,
    inviteOperationId: invite === null ? null : operation(invite),
    expiresAtMs,
    shortCode: null,
    shortCodeLifetime: null,
    shortCodeExpiresAtMs: null,
  };
}

describe("the stored document", () => {
  it("round-trips, and holds no code", () => {
    const book = { [operation(1)]: { accountId: AIKO, spaceId: SPACE, expiresAtMs: NOW + DAY } };
    expect(parsePersonCodeBook(serializePersonCodeBook(book))).toEqual(book);
    expect(parsePersonCodeBook(serializePersonCodeBook(EMPTY_PERSON_CODE_BOOK))).toEqual({});
  });

  it("reads nothing from a missing, broken or foreign document", () => {
    expect(parsePersonCodeBook(null)).toEqual({});
    expect(parsePersonCodeBook("not json")).toEqual({});
    expect(parsePersonCodeBook("[1,2]")).toEqual({});
    expect(parsePersonCodeBook(JSON.stringify({ version: 2, people: {} }))).toEqual({});
    expect(parsePersonCodeBook(JSON.stringify({ version: 1, people: {}, extra: true }))).toEqual({});
    expect(parsePersonCodeBook(JSON.stringify({ version: 1 }))).toEqual({});
  });

  it("drops an entry that is not in the strict form and keeps the others", () => {
    const stored = JSON.stringify({
      version: 1,
      people: {
        [operation(1)]: { accountId: AIKO, spaceId: SPACE, expiresAtMs: NOW + DAY },
        [operation(2)]: { accountId: AIKO, spaceId: SPACE },
        [operation(3)]: "Aiko",
      },
    });
    expect(Object.keys(parsePersonCodeBook(stored))).toEqual([operation(1)]);
  });
});

describe("pruneRecordedPersonCodes: an entry ends with its invite", () => {
  const book = {
    [operation(1)]: { accountId: AIKO, spaceId: SPACE, expiresAtMs: NOW + DAY },
    [operation(2)]: { accountId: KENJI, spaceId: SPACE, expiresAtMs: NOW + 2 * DAY },
    [operation(3)]: { accountId: AIKO, spaceId: OTHER_SPACE, expiresAtMs: NOW + 3 * DAY },
    [operation(4)]: { accountId: KENJI, spaceId: SPACE, expiresAtMs: NOW - 1 },
  };

  it("drops an invite no code stands for now (revoked, or cancelled) and one that ended", () => {
    const kept = pruneRecordedPersonCodes(book, SPACE, [code("AAAA-1111", NOW + DAY, 1)], NOW);
    expect(Object.keys(kept).sort()).toEqual([operation(1), operation(3)]);
  });

  it("leaves another Space's entries alone even though its list did not name them", () => {
    const kept = pruneRecordedPersonCodes(book, SPACE, [], NOW);
    expect(Object.keys(kept)).toEqual([operation(3)]);
  });

  it("hands back the same book when nothing ended", () => {
    const live = [code("AAAA-1111", NOW + DAY, 1), code("BBBB-2222", NOW + 2 * DAY, 2)];
    const fresh = { [operation(1)]: book[operation(1)], [operation(2)]: book[operation(2)] };
    expect(pruneRecordedPersonCodes(fresh, SPACE, live, NOW)).toBe(fresh);
  });
});
