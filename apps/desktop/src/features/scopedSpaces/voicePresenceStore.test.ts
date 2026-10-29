import { invoke } from "@tauri-apps/api/core";
import { beforeEach, expect, it, vi } from "vitest";
import { holdVoicePresence, refreshVoicePresence, voicePresenceOf } from "./voicePresenceStore";
import { scopedVoiceStore } from "./scopedVoiceStore";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

beforeEach(() => { vi.mocked(invoke).mockReset(); });

const space = "a".repeat(64), peer = "b".repeat(64);
const answer = (rttMs: number) => ({ members: [{ accountId: peer, online: true, link: { path: "direct", rttMs } }] });
function deferred() {
  let resolve!: (value: unknown) => void;
  const promise = new Promise((done) => { resolve = done; });
  return { promise, resolve };
}
const settle = async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); };

it("rejects presence from a released holder after immediate rejoin", async () => {
  const old = deferred(), fresh = deferred();
  vi.mocked(invoke).mockReturnValueOnce(old.promise).mockReturnValueOnce(fresh.promise);
  const release = holdVoicePresence(space);
  refreshVoicePresence(space);
  release();
  const leave = holdVoicePresence(space);
  try {
    refreshVoicePresence(space);
    old.resolve(answer(99));
    await settle();
    const staleLinks = voicePresenceOf(space).links.size;
    fresh.resolve(answer(10));
    await settle();
    expect(staleLinks).toBe(0);
    expect(voicePresenceOf(space).links.get(peer)?.rttMs).toBe(10);
  } finally { leave(); }
});

it("rejects presence across same-account voice activation", async () => {
  const old = deferred();
  vi.mocked(invoke).mockReturnValueOnce(old.promise);
  const leave = holdVoicePresence(space);
  try {
    refreshVoicePresence(space);
    const state = scopedVoiceStore.getState();
    state.activateAccount(state.accountId ?? "a", state.shortcut);
    old.resolve(answer(99));
    await settle();
    expect(voicePresenceOf(space).links.size).toBe(0);
  } finally { leave(); }
});
