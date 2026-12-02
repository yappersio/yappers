import { describe, expect, it } from "vitest";

import {
  activityText,
  parsePresenceActivity,
  sharedActivityLabel,
} from "./presenceActivity";

const text = {
  playing: (name: string) => `Playing ${name}`,
  listening: (name: string) => `Listening to ${name}`,
  using: (name: string) => `In ${name}`,
};

describe("activity text", () => {
  it("names the three kinds the way the API does", () => {
    expect(activityText({ kind: "playing", name: "Counter-Strike 2", startedAtMs: null }, text))
      .toBe("Playing Counter-Strike 2");
    expect(activityText({ kind: "listening", name: "Song", startedAtMs: null }, text))
      .toBe("Listening to Song");
    expect(activityText({ kind: "using", name: "Visual Studio Code", startedAtMs: null }, text))
      .toBe("In Visual Studio Code");
  });

  it("shows an activity only for an online, visible presence", () => {
    const activity = { kind: "playing" as const, name: "Counter-Strike 2", startedAtMs: null };
    expect(sharedActivityLabel({ state: "online", hidden: false, activity }, text))
      .toBe("Playing Counter-Strike 2");
    expect(sharedActivityLabel({ state: "online", hidden: true, activity }, text)).toBeNull();
    expect(sharedActivityLabel({ state: "offline", hidden: false, activity }, text)).toBeNull();
    expect(sharedActivityLabel({ state: "unknown", hidden: false, activity }, text)).toBeNull();
    expect(sharedActivityLabel({ state: "online", hidden: false }, text)).toBeNull();
  });
});

describe("the activity wire shape", () => {
  it("rejects an unknown kind, an empty name, an over-long name or a wrong key set", () => {
    expect(() => parsePresenceActivity({ kind: "watching", name: "x", startedAtMs: null }, "a"))
      .toThrow();
    expect(() => parsePresenceActivity({ kind: "playing", name: "", startedAtMs: null }, "a"))
      .toThrow();
    expect(() => parsePresenceActivity({ kind: "playing", name: "x".repeat(97), startedAtMs: null }, "a"))
      .toThrow();
    expect(() => parsePresenceActivity({ kind: "playing", name: "x", startedAtMs: null, extra: 1 }, "a"))
      .toThrow();
  });

  it("keeps an optional start time and null", () => {
    expect(parsePresenceActivity({ kind: "using", name: "Code", startedAtMs: 42 }, "a"))
      .toEqual({ kind: "using", name: "Code", startedAtMs: 42 });
    expect(parsePresenceActivity({ kind: "using", name: "Code", startedAtMs: null }, "a"))
      .toEqual({ kind: "using", name: "Code", startedAtMs: null });
  });
});
