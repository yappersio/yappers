import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

import type { InviteRow } from "./inviteFlow";
import { pickerNote } from "./inviteNote";

const AIKO = { accountId: "a".repeat(64), name: "Aiko" };
const KENJI = { accountId: "b".repeat(64), name: "Kenji" };

function row(person: typeof AIKO, kind: "delivered" | "queued" | "failed"): InviteRow {
  return {
    person,
    status: kind === "failed" ? { kind, errorCode: "packet_delivery_failed", retryable: true } : { kind },
    inviteOperationId: null,
    deliveryId: "delivery",
    attempt: 1,
  };
}

const IDLE = { chosen: [], rows: [], skipped: [], finished: false };
const words = enCatalog.inviteFlow;

describe("pickerNote: the line beside Cancel and Invite", () => {
  it("says what Invite does until someone is picked, then how many are", () => {
    expect(pickerNote(IDLE, words)).toEqual({ tone: "neutral", text: words.picker.hint, dismissible: false });
    expect(pickerNote({ ...IDLE, chosen: [AIKO] }, words).text).toBe("1 person picked");
    expect(pickerNote({ ...IDLE, chosen: [AIKO, KENJI] }, words).text).toBe("2 people picked");
  });

  it("says how the run ended, in a positive tone when everyone went out", () => {
    const note = pickerNote(
      { ...IDLE, rows: [row(AIKO, "delivered"), row(KENJI, "queued")], finished: true },
      words,
    );
    expect(note.tone).toBe("positive");
    expect(note.dismissible).toBe(true);
    expect(note.text).toBe("2 invites sent: 1 delivered, 1 on the way.");
  });

  it("hands a successful run to the phone toast instead of the picker line", () => {
    const note = pickerNote(
      { ...IDLE, rows: [row(AIKO, "delivered"), row(KENJI, "queued")], finished: true },
      words,
      true,
    );
    expect(note).toEqual({ tone: "neutral", text: words.picker.hint, dismissible: false });
  });

  it("warns when someone failed, and points at the people still picked", () => {
    const note = pickerNote(
      { chosen: [KENJI], rows: [row(AIKO, "queued"), row(KENJI, "failed")], skipped: [], finished: true },
      words,
    );
    expect(note.tone).toBe("warning");
    expect(note.text).toContain("1 of 2 invites sent, 1 failed");
  });

  it("names who was left out and why, also when no run started", () => {
    const note = pickerNote({ ...IDLE, skipped: [{ person: KENJI, reason: "member" }] }, words);
    expect(note).toEqual({
      tone: "warning",
      text: "Kenji is already in this Space, so no invite was sent.",
      dismissible: true,
    });
    const blocked = pickerNote({ ...IDLE, skipped: [{ person: AIKO, reason: "blocked" }] }, words);
    expect(blocked.text).toBe("You blocked Aiko, so no invite was sent.");
    const gone = pickerNote({ ...IDLE, skipped: [{ person: AIKO, reason: "not_friend" }] }, words);
    expect(gone.text).toBe("Aiko is no longer your friend, so no invite was sent.");
  });

  it("puts the summary and the left-out people in one line", () => {
    const note = pickerNote(
      {
        chosen: [],
        rows: [row(AIKO, "delivered")],
        skipped: [{ person: KENJI, reason: "member" }],
        finished: true,
      },
      words,
    );
    expect(note.tone).toBe("warning");
    expect(note.text).toBe("Invite delivered. Kenji is already in this Space, so no invite was sent.");
  });

  it("groups several people left out into one sentence", () => {
    const note = pickerNote(
      {
        ...IDLE,
        skipped: [
          { person: AIKO, reason: "member" },
          { person: KENJI, reason: "blocked" },
        ],
      },
      words,
    );
    expect(note.text).toBe("2 people were left out: they joined this Space or are no longer available.");
  });

  it("speaks Turkish through the same words", () => {
    const note = pickerNote({ ...IDLE, chosen: [AIKO, KENJI] }, trCatalog.inviteFlow);
    expect(note.text).toBe("2 ki\u015fi se\u00e7ildi");
  });
});
