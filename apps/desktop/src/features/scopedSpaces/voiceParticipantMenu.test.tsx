import { isValidElement } from "react";
import { describe, expect, it, vi } from "vitest";

import { MAX_VOICE_PEER_GAIN_PERCENT } from "../../bridge/scopedVoiceBridge";
import { voiceMessages as en } from "../../i18n/catalogs/en/voice";
import { voiceMessages as tr } from "../../i18n/catalogs/tr/voice";
import type {
  HubMenuEntry,
  HubMenuItem,
  HubMenuSliderItem,
} from "../../shared/ui/primitive/menuModel";

import { VOLUME_STEP_PERCENT } from "./scopedVoicePeerVolumes";
import {
  voiceParticipantMenuEntries,
  volumeFailureText,
  type VoiceParticipantMenuInput,
} from "./voiceParticipantMenu";

function input(overrides: Partial<VoiceParticipantMenuInput> = {}): VoiceParticipantMenuInput {
  return {
    text: en,
    volume: { gainPercent: 100, muted: false },
    failureCode: null,
    relationItems: [],
    onVolumeChange: () => {},
    onVolumeCommit: () => {},
    onToggleMute: () => {},
    ...overrides,
  };
}

function slider(entries: readonly HubMenuEntry[]): HubMenuSliderItem {
  const found = entries.find((entry) => entry.kind === "slider");
  if (found === undefined || found.kind !== "slider") throw new Error("no slider entry");
  return found;
}

function item(entries: readonly HubMenuEntry[], id: string): HubMenuItem {
  const found = entries.find((entry) => entry.id === id);
  if (found === undefined || (found.kind !== undefined && found.kind !== "item")) {
    throw new Error(`no item ${id}`);
  }
  return found as HubMenuItem;
}

describe("voiceParticipantMenuEntries", () => {
  it("offers a slider over 0..=200 percent and Mute for me, and nothing else alone", () => {
    const entries = voiceParticipantMenuEntries(input());
    expect(entries.map((entry) => entry.id)).toEqual(["volume", "mute"]);
    const volume = slider(entries);
    expect(volume).toMatchObject({
      label: "Volume",
      value: 100,
      min: 0,
      max: MAX_VOICE_PEER_GAIN_PERCENT,
      step: VOLUME_STEP_PERCENT,
    });
    expect(MAX_VOICE_PEER_GAIN_PERCENT).toBe(200);
    expect(item(entries, "mute").label).toBe("Mute for me");
  });

  it("opens the person's profile first when the app can show one", () => {
    const onOpenProfile = vi.fn();
    const entries = voiceParticipantMenuEntries(input({ onOpenProfile }));
    expect(entries.map((entry) => entry.id)).toEqual(["profile", "volume", "mute"]);
    expect(item(entries, "profile").label).toBe("View profile");
    void item(entries, "profile").onSelect();
    expect(onOpenProfile).toHaveBeenCalledTimes(1);
    expect(item(voiceParticipantMenuEntries(input({ text: tr, onOpenProfile })), "profile").label)
      .toBe("Profili görüntüle");
  });

  it("shows the person's volume and says it in words", () => {
    const entries = voiceParticipantMenuEntries(
      input({ volume: { gainPercent: 150, muted: false } }),
    );
    const volume = slider(entries);
    expect(volume.value).toBe(150);
    expect(volume.format?.(150)).toBe("150%");
    const turkish = voiceParticipantMenuEntries(input({ text: tr }));
    expect(slider(turkish).format?.(150)).toBe("%150");
    expect(slider(turkish).label).toBe("Ses düzeyi");
  });

  it("names the mute after what choosing it does", () => {
    const muted = voiceParticipantMenuEntries(input({ volume: { gainPercent: 100, muted: true } }));
    expect(item(muted, "mute").label).toBe("Unmute for me");
    const trMuted = voiceParticipantMenuEntries(
      input({ text: tr, volume: { gainPercent: 100, muted: true } }),
    );
    expect(item(trMuted, "mute").label).toBe("Benim i\u00e7in sesini a\u00e7");
    expect(isValidElement(item(muted, "mute").icon)).toBe(true);
  });

  it("offers their soundboard sounds' own volume and mute after the voice's", () => {
    const onVolumeCommit = vi.fn();
    const onToggleMute = vi.fn();
    const entries = voiceParticipantMenuEntries(input({
      soundboard: {
        setting: { gainPercent: 60, muted: true },
        onVolumeChange: () => {},
        onVolumeCommit,
        onToggleMute,
      },
    }));
    expect(entries.map((entry) => entry.id)).toEqual(["volume", "mute", "soundboard-volume", "soundboard-mute"]);
    const sounds = entries.find((entry) => entry.id === "soundboard-volume") as HubMenuSliderItem;
    expect(sounds).toMatchObject({ label: "Soundboard volume", value: 60, min: 0, max: 200 });
    sounds.onValueCommit?.(80);
    expect(onVolumeCommit).toHaveBeenCalledWith(80);
    expect(item(entries, "soundboard-mute").label).toBe("Unmute their sounds");
    void item(entries, "soundboard-mute").onSelect();
    expect(onToggleMute).toHaveBeenCalledTimes(1);
  });

  it("keeps a muted person's slider where it was, so unmuting returns to that volume", () => {
    const entries = voiceParticipantMenuEntries(input({ volume: { gainPercent: 140, muted: true } }));
    expect(slider(entries).value).toBe(140);
  });

  it("puts the person actions below a separator", () => {
    const message: HubMenuEntry = { id: "message", label: "Message", onSelect: () => {} };
    const block: HubMenuEntry = { id: "block", label: "Block", tone: "danger", onSelect: () => {} };
    const entries = voiceParticipantMenuEntries(input({ relationItems: [message, block] }));
    expect(entries.map((entry) => entry.id)).toEqual([
      "volume",
      "mute",
      "person",
      "message",
      "block",
    ]);
    expect(entries[2]?.kind).toBe("separator");
  });

  it("says under the slider why the last change did not hold", () => {
    expect(slider(voiceParticipantMenuEntries(input())).description).toBeUndefined();
    const notKept = slider(
      voiceParticipantMenuEntries(input({ failureCode: "scoped_storage_unavailable" })),
    );
    expect(notKept.description).toBe(en.volumeNotKept);
    const refused = slider(voiceParticipantMenuEntries(input({ failureCode: "scoped_rejected" })));
    expect(refused.description).toBe(en.volumeRefused);
    expect(volumeFailureText("backend_unavailable", tr)).toBe(tr.volumeRefused);
    expect(volumeFailureText("scoped_storage_unavailable", tr)).toBe(tr.volumeNotKept);
  });

  it("hands the slider's values and the mute choice on", () => {
    const onVolumeChange = vi.fn();
    const onVolumeCommit = vi.fn();
    const onToggleMute = vi.fn();
    const entries = voiceParticipantMenuEntries(
      input({ onVolumeChange, onVolumeCommit, onToggleMute }),
    );
    const volume = slider(entries);
    volume.onValueChange(120);
    volume.onValueCommit?.(125);
    void item(entries, "mute").onSelect();
    expect(onVolumeChange).toHaveBeenCalledWith(120);
    expect(onVolumeCommit).toHaveBeenCalledWith(125);
    expect(onToggleMute).toHaveBeenCalledTimes(1);
  });
});

describe("the link's words", () => {
  it("head the menu as its first, unpressable line when the person has a link", () => {
    const entries = voiceParticipantMenuEntries(input({ detail: "Through a relay · 140 ms" }));
    expect(entries[0]).toMatchObject({ kind: "group", label: "Through a relay · 140 ms" });
    expect(entries).toHaveLength(1);
    expect(voiceParticipantMenuEntries(input({ detail: null })).map(entry => entry.id))
      .toEqual(["volume", "mute"]);
  });
});
