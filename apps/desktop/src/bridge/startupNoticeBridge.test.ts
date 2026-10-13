import {afterEach, describe, expect, it} from "vitest";
import {parseStartupStoreNotice} from "./startupNoticeBridge";

const runtime = globalThis as typeof globalThis & {__YAPPERS_IOS__?: boolean};

describe("optional startup store notice IPC", () => {
  afterEach(() => { delete runtime.__YAPPERS_IOS__; });
  it("reads the iOS backup notice only on iOS", () => {
    const notice = {kind:"ios_backup_exclusion_failed"};
    expect(parseStartupStoreNotice(notice)).toBeNull();
    runtime.__YAPPERS_IOS__ = true;
    expect(parseStartupStoreNotice(notice)).toEqual(notice);
  });
  it("ignores absent or future notices without a startup/authority failure", () => {
    expect(parseStartupStoreNotice(null)).toBeNull();
    expect(parseStartupStoreNotice({kind:"future_notice",opaque:true})).toBeNull();
  });
  it.each([3, "notice", [{kind:"ios_backup_exclusion_failed"}]])("rejects a notice that is not an object", (value) => {
    expect(()=>parseStartupStoreNotice(value)).toThrow("invalid startup notice");
  });
});
