import { describe, expect, it } from "vitest";
import { isSendDiagnostics } from "./sendDiagnostics";

describe("the hidden /send-diags command", () => {
  it("runs in a DM or the user's own notes", () => {
    expect(isSendDiagnostics("/send-diags", "dm")).toBe(true);
    expect(isSendDiagnostics("  /send-diags  ", "notes")).toBe(true);
  });

  it("never runs in a Space channel", () => {
    expect(isSendDiagnostics("/send-diags", "space")).toBe(false);
  });
});
