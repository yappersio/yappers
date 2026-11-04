import { describe, expect, it, vi } from "vitest";
import { applyMailboxDraft, mailboxDraftDirty, mailboxSettingInput, parseMailboxRouteText, testMailboxRouteText, toMailboxDraft } from "./mailboxSettingsModel";
import type { MailboxSettings } from "../../bridge/mailboxSettingsBridge";
const SOURCE = {storeId:Array(16).fill(1),serviceKey:Array(32).fill(2),catalogEntry:[0,255]};
const SETTINGS: MailboxSettings = {accountId:"a".repeat(64),canChange:true,pendingDevices:0,status:"missing_catalog",deliveryHealth:"unavailable",choice:"custom",customSources:[SOURCE],operatorAvailable:false,configuredStores:[],unavailableStores:[]};
describe("mailbox catalog draft", () => {
  it("round trips exact source bytes and only sends explicit sources", () => {
    const draft = toMailboxDraft(SETTINGS);
    expect(mailboxDraftDirty(draft,SETTINGS)).toBe(false);
    expect(mailboxSettingInput(draft)).toEqual({ok:true,input:{choice:"custom",sources:[SOURCE]}});
    expect(mailboxDraftDirty({...draft,choice:"operator"},SETTINGS)).toBe(true);
    expect(mailboxSettingInput({choice:"operator",customText:"{"})).toEqual({ok:true,input:{choice:"operator"}});
  });
  it("refuses malformed or endpoint-only configuration before applying", async () => {
    for (const text of ["", "{", JSON.stringify({endpoint_id:"a".repeat(64)}), JSON.stringify(Array(65).fill(SOURCE)), "x".repeat(1024*1024+1)]) {
      const apply=vi.fn();
      expect((await applyMailboxDraft({choice:"custom",customText:text},apply)).kind).toBe("invalid");
      expect(apply).not.toHaveBeenCalled();
    }
    expect(parseMailboxRouteText(JSON.stringify([{...SOURCE,catalogEntry:Array(2363).fill(0)}])).ok).toBe(false);
  });
  it("tests one explicit source and retains scoped failure", async () => {
    const test = vi.fn().mockResolvedValue({ok:false,connectMs:null,error:"not_a_mailbox"});
    const text = JSON.stringify([SOURCE]);
    expect(await testMailboxRouteText(text,test)).toEqual({kind:"failed",text,error:"not_a_mailbox"});
    expect(test).toHaveBeenCalledWith(SOURCE);
    test.mockClear();
    expect((await testMailboxRouteText(JSON.stringify([SOURCE,SOURCE]),test)).kind).toBe("failed");
    expect(test).not.toHaveBeenCalled();
  });
});
