import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { getMailboxSettings, parseMailboxSource, parseMailboxSources, setMailboxSettings, testMailbox } from "./mailboxSettingsBridge";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const SOURCE = { storeId: Array(16).fill(4), serviceKey: Array(32).fill(5), catalogEntry: [0, 128, 255] };
const SETTINGS = { accountId: "a".repeat(64), canChange: true, pendingDevices: 0, status: "missing_catalog", deliveryHealth: "unavailable", signup: null, choice: "operator", customSources: null, operatorAvailable: false, configuredStores: [], unavailableStores: [] };
beforeEach(() => vi.mocked(invoke).mockReset());
describe("current mailbox configuration bridge", () => {
  it("retains exact opaque entry bytes and checks explicit pin shapes", () => {
    expect(parseMailboxSource(SOURCE, "source")).toEqual(SOURCE);
    for (const value of [ { ...SOURCE, storeId: [0] }, { ...SOURCE, serviceKey: Array(33).fill(0) }, { ...SOURCE, catalogEntry: [256] }, { ...SOURCE, catalogEntry: Array(2363).fill(0) }, { ...SOURCE, endpoint_id: "x" } ]) {
      expect(() => parseMailboxSource(value, "source")).toThrow();
    }
    expect(() => parseMailboxSources(Array(65).fill(SOURCE), "sources")).toThrow();
  });
  it("does not accept endpoint-only routes or an embedded-device choice", async () => {
    expect(() => parseMailboxSource({endpoint_id:"a".repeat(64),relay_urls:[]}, "source")).toThrow();
    vi.mocked(invoke).mockResolvedValue({...SETTINGS, choice:"this_device"});
    await expect(getMailboxSettings()).rejects.toThrow();
  });
  it("reads independently reported configured and unavailable services", async () => {
    const settings = {...SETTINGS, configuredStores:["a".repeat(32)], unavailableStores:["b".repeat(32)]};
    vi.mocked(invoke).mockResolvedValue(settings);
    await expect(getMailboxSettings()).resolves.toEqual(settings);
    vi.mocked(invoke).mockResolvedValue({...settings, configuredStores:["a".repeat(64)]});
    await expect(getMailboxSettings()).rejects.toThrow();
  });
  it("reads the active signup solve as bits and a start time", async () => {
    const signup = { bits: 16, startedAt: 1_700_000_000_000 };
    vi.mocked(invoke).mockResolvedValue({ ...SETTINGS, signup });
    await expect(getMailboxSettings()).resolves.toMatchObject({ signup });
    for (const value of [{ bits: 64, startedAt: 1 }, { bits: 12 }, { bits: 12, startedAt: 1, store: "a" }, { bits: 12, startedAt: -1 }]) {
      vi.mocked(invoke).mockResolvedValue({ ...SETTINGS, signup: value });
      await expect(getMailboxSettings()).rejects.toThrow();
    }
  });
  it("keeps unfinished account setup distinct from configured service pins", async () => {
    const pending = {...SETTINGS, status:"setup_pending", configuredStores:["a".repeat(32)]};
    vi.mocked(invoke).mockResolvedValue(pending);
    await expect(getMailboxSettings()).resolves.toEqual(pending);
  });
  it("sends current configuration keys and probes an explicit pin", async () => {
    vi.mocked(invoke).mockResolvedValue({...SETTINGS, choice:"custom", customSources:[SOURCE]});
    await setMailboxSettings({choice:"custom", sources:[SOURCE]});
    expect(invoke).toHaveBeenLastCalledWith("set_mailbox_settings", {settings:{choice:"custom",sources:[SOURCE]}});
    vi.mocked(invoke).mockResolvedValue({ok:true,connectMs:42,error:null});
    await expect(testMailbox(SOURCE)).resolves.toEqual({ok:true,connectMs:42,error:null});
    expect(invoke).toHaveBeenLastCalledWith("test_mailbox", {source:SOURCE});
  });
  it("refuses mismatched response choices and malformed probe outcomes", async () => {
    vi.mocked(invoke).mockResolvedValue({...SETTINGS,deliveryHealth:"ready"});
    await expect(getMailboxSettings()).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValue({...SETTINGS,customSources:[SOURCE]});
    await expect(getMailboxSettings()).rejects.toThrow();
    for (const outcome of [{ok:true,connectMs:null,error:null},{ok:false,connectMs:3,error:"unavailable"},{ok:false,connectMs:null,error:"invalid_route"}]) {
      vi.mocked(invoke).mockResolvedValue(outcome);
      await expect(testMailbox(SOURCE)).rejects.toThrow();
    }
  });
});
