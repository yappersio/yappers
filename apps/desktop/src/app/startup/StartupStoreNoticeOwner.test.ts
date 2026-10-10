import {describe, expect, it, vi} from "vitest";
import {createStartupStoreNoticeSession} from "./StartupStoreNoticeOwner";
import type {StartupStoreNotice} from "../../bridge/startupNoticeBridge";
import {feedbackMessages as en} from "../../i18n/catalogs/en/feedback";
import {feedbackMessages as tr} from "../../i18n/catalogs/tr/feedback";

const notice:StartupStoreNotice={kind:"legacy_linux_store",chosenPath:"/new",legacyPath:"/old"};
describe("startup store notice delivery lifetime",()=>{
  it("Strict replay shares one read and only its live setup publishes/acknowledges",async()=>{
    let resolve!: (value:StartupStoreNotice)=>void;
    const pending=new Promise<StartupStoreNotice>(done=>{resolve=done;});
    const read=vi.fn(()=>pending),ack=vi.fn(async()=>true),publish=vi.fn();
    const session=createStartupStoreNoticeSession(read,ack);let first=true;
    const disposed=session.deliver(()=>first,publish);first=false;
    const live=session.deliver(()=>true,publish);resolve(notice);await Promise.all([disposed,live]);
    expect(read).toHaveBeenCalledTimes(1);expect(publish).toHaveBeenCalledTimes(1);expect(publish).toHaveBeenCalledWith(notice);expect(ack).toHaveBeenCalledTimes(1);
    await session.deliver(()=>true,publish);expect(publish).toHaveBeenCalledTimes(1);expect(ack).toHaveBeenCalledTimes(1);
  });
  it("an unmounted/covered consumer never consumes a still-pending notice",async()=>{
    const ack=vi.fn(async()=>true),publish=vi.fn();const session=createStartupStoreNoticeSession(async()=>notice,ack);
    await session.deliver(()=>false,publish);expect(publish).not.toHaveBeenCalled();expect(ack).not.toHaveBeenCalled();
    await session.deliver(()=>true,publish);expect(publish).toHaveBeenCalledTimes(1);expect(ack).toHaveBeenCalledTimes(1);
  });
  it("publication failure remains retryable and is not acknowledged",async()=>{
    const ack=vi.fn(async()=>true);const session=createStartupStoreNoticeSession(async()=>notice,ack);
    await expect(session.deliver(()=>true,()=>{throw new Error("not mounted");})).rejects.toThrow("not mounted");expect(ack).not.toHaveBeenCalled();
    const publish=vi.fn();await session.deliver(()=>true,publish);expect(publish).toHaveBeenCalledTimes(1);
  });
  it("IPC failure does not poison later mounting or force a startup wait",async()=>{
    const read=vi.fn<()=>Promise<StartupStoreNotice|null>>().mockRejectedValueOnce(new Error("optional IPC unavailable")).mockResolvedValueOnce(notice);
    const publish=vi.fn(),session=createStartupStoreNoticeSession(read,async()=>true);
    await expect(session.deliver(()=>true,publish)).rejects.toThrow("optional IPC unavailable");
    await session.deliver(()=>true,publish);expect(read).toHaveBeenCalledTimes(2);expect(publish).toHaveBeenCalledTimes(1);
  });
  it("ack retry never duplicates a successfully published notification",async()=>{
    const ack=vi.fn<()=>Promise<boolean>>().mockRejectedValueOnce(new Error("temporarily unavailable")).mockResolvedValueOnce(true);
    const publish=vi.fn(),session=createStartupStoreNoticeSession(async()=>notice,ack);
    await session.deliver(()=>true,publish);await session.deliver(()=>true,publish);await session.deliver(()=>true,publish);
    expect(publish).toHaveBeenCalledTimes(1);expect(ack).toHaveBeenCalledTimes(2);
  });
  it("a platform without notice neither displays nor acknowledges",async()=>{
    const ack=vi.fn(async()=>true),publish=vi.fn(),session=createStartupStoreNoticeSession(async()=>null,ack);
    await session.deliver(()=>true,publish);expect(publish).not.toHaveBeenCalled();expect(ack).not.toHaveBeenCalled();
  });
  it("EN/TR describe the actual selected and untouched locations without a merge/sync promise",()=>{
    expect(en.startupStoreConflictTitle).toBe("Yappers data was found in two locations.");
    expect(tr.startupStoreConflictTitle).toBe("Yappers verisi iki konumda bulundu.");
    expect(en.startupStoreConflictDetail("/new","/old")).toBe("Using /new. /old was left unchanged.");
    expect(tr.startupStoreConflictDetail("/new","/old")).toBe("/new kullanılıyor. /old değiştirilmedi.");
  });
});
