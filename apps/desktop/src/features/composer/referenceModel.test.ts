import { describe, expect, it } from "vitest";

import { adjustReferences, pickedReference, referencesForSend } from "./referenceModel";

describe("composer references", () => {
  it("records the marker and name a pick wrote", () => {
    expect(pickedReference(5, "#", "general", "channel", "c1")).toEqual({
      start: 5,
      end: 13,
      kind: "channel",
      id: "c1",
    });
  });

  it("types after a reference without touching it", () => {
    const references = [pickedReference(5, "#", "general", "channel", "c1")];
    expect(adjustReferences("hello #general", "hello #general today", references)).toEqual(
      references,
    );
  });

  it("text typed before a mention shifts its span", () => {
    expect(
      adjustReferences("hello #general", "hi there hello #general", [
        pickedReference(5, "#", "general", "channel", "c1"),
      ])[0],
    ).toEqual({ start: 14, end: 22, kind: "channel", id: "c1" });
  });

  it("editing inside a picked mention drops its reference", () => {
    expect(
      adjustReferences("hello #general", "hello #genral", [
        pickedReference(5, "#", "general", "channel", "c1"),
      ]),
    ).toEqual([]);
  });

  it("drops a reference whose marker or name is deleted", () => {
    expect(
      adjustReferences("hello #general", "hello ", [
        pickedReference(5, "#", "general", "channel", "c1"),
      ]),
    ).toEqual([]);
  });

  it("shifts for send when leading spaces are trimmed", () => {
    expect(
      referencesForSend("  #general hi", "#general hi", [
        pickedReference(2, "#", "general", "channel", "c1"),
      ]),
    ).toEqual([{ start: 0, end: 8, kind: "channel", id: "c1" }]);
  });
});
