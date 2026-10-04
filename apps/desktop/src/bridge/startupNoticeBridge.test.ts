import {describe, expect, it} from "vitest";
import {parseStartupStoreNotice} from "./startupNoticeBridge";

describe("optional startup store notice IPC", () => {
  it("reads known local path metadata as plain data", () => {
    const notice = {kind:"legacy_linux_store",chosenPath:"/home/person/new",legacyPath:"/home/person/older"};
    expect(parseStartupStoreNotice(notice)).toEqual(notice);
  });
  it("ignores absent or future notices without a startup/authority failure", () => {
    expect(parseStartupStoreNotice(null)).toBeNull();
    expect(parseStartupStoreNotice({kind:"future_notice",opaque:true})).toBeNull();
  });
  it.each(["", null, 3, "bad\0path"])("rejects malformed known metadata without reflecting path data in the error", (chosenPath) => {
    expect(()=>parseStartupStoreNotice({kind:"legacy_linux_store",chosenPath,legacyPath:"/old"})).toThrow("invalid startup notice path");
  });
});
