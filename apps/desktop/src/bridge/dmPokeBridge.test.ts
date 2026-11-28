import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  DM_POKE_RECEIVED_EVENT,
  getDmPokeState,
  getPokeSettings,
  listenForDmPokes,
  parseDmPokeReceived,
  sendDmPoke,
  setDmPokeMuted,
  setPokeReceive,
} from "./dmPokeBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const ACCOUNT = "1".repeat(64);
const PEER = "2".repeat(64);

const received = {
  accountId: ACCOUNT,
  sessionId: "3",
  networkGeneration: "4",
  pokeGeneration: "5",
  peerAccountId: PEER,
  atMs: 1_700_000_000_000,
};

const state = {
  accountId: ACCOUNT,
  peerAccountId: PEER,
  selfAcceptsPokes: true,
  accepted: true,
  peerAcceptsPokes: true,
  online: true,
  cooldownMs: 0,
  muted: false,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

describe("DM poke bridge", () => {
  it("sends and reads the outcome", async () => {
    vi.mocked(invoke).mockResolvedValue({
      accountId: ACCOUNT,
      sessionId: "3",
      networkGeneration: "4",
      outcome: "written",
    });
    await expect(sendDmPoke(PEER)).resolves.toMatchObject({ outcome: "written" });
    expect(invoke).toHaveBeenCalledWith("send_dm_poke", { peerAccountId: PEER });
  });

  it("reads the gate state and settings", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(state).mockResolvedValueOnce({ receivePokes: true });
    await expect(getDmPokeState(PEER)).resolves.toEqual(state);
    await expect(getPokeSettings()).resolves.toEqual({ receivePokes: true });
    expect(invoke).toHaveBeenNthCalledWith(1, "dm_poke_state", { peerAccountId: PEER });
    expect(invoke).toHaveBeenNthCalledWith(2, "dm_poke_settings");
  });

  it("sets a local mute and validates its answer", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...state, muted: true });
    await expect(setDmPokeMuted(PEER, true)).resolves.toMatchObject({ muted: true });
    expect(invoke).toHaveBeenCalledWith("set_dm_poke_muted", { peerAccountId: PEER, muted: true });
    expect(() => setDmPokeMuted("bad", true)).toThrow("peerAccountId is invalid");
    expect(() => setDmPokeMuted(PEER, "yes" as never)).toThrow("muted is invalid");
  });

  it("republishes the signed opt-in through the profile command", async () => {
    vi.mocked(invoke).mockResolvedValue({});
    await setPokeReceive(true);
    expect(invoke).toHaveBeenCalledWith("set_poke_receive", { enabled: true });
    expect(() => setPokeReceive("yes" as never)).toThrow("receivePokes is invalid");
  });

  it("refuses malformed states and settings", async () => {
    for (const bad of [
      { ...state, extra: 1 },
      { ...state, online: "yes" },
      { ...state, cooldownMs: -1 },
      { ...state, accountId: "short" },
    ]) {
      vi.mocked(invoke).mockResolvedValue(bad);
      await expect(getDmPokeState(PEER)).rejects.toThrow();
    }
    vi.mocked(invoke).mockResolvedValue({ receivePokes: "on" });
    await expect(getPokeSettings()).rejects.toThrow();
  });

  it("reads a received poke and drops malformed events", async () => {
    expect(parseDmPokeReceived(received)).toEqual(received);
    for (const bad of [
      null,
      { ...received, extra: 1 },
      { ...received, peerAccountId: null },
      { ...received, atMs: -1 },
      { ...received, accountId: null, pokeGeneration: "5" },
    ]) {
      expect(() => parseDmPokeReceived(bad)).toThrow();
    }
    let deliver: (event: { payload: unknown }) => void = () => undefined;
    vi.mocked(listen).mockImplementation(async (name, handler) => {
      expect(name).toBe(DM_POKE_RECEIVED_EVENT);
      deliver = handler as typeof deliver;
      return () => undefined;
    });
    const seen: unknown[] = [];
    await listenForDmPokes((event) => seen.push(event));
    deliver({ payload: received });
    deliver({ payload: { ...received, extra: 1 } });
    expect(seen).toEqual([received]);
  });
});
