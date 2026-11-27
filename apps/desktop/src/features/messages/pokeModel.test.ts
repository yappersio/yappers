import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/contactsBridge";

import {
  isPokeCommand,
  pokeCooldownSeconds,
  pokeFlashKind,
  pokeGate,
  pokeReasonMessage,
} from "./pokeModel";

const contact = (acceptsPokes: boolean): ContactSnapshot =>
  ({
    accountId: "b".repeat(64),
    state: "accepted",
    requestId: null,
    profile: {
      displayName: "Aiko",
      about: null,
      status: null,
      hasAvatar: false,
      photoHash: null,
      banner: null,
      revision: 1,
      acceptsPokes,
    },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  }) as ContactSnapshot;

const copy = {
  peerOff: (name: string) => `${name} doesn't accept pokes`,
  offline: "Not online",
  muted: (name: string) => `You don't accept pokes from ${name}`,
  wait: (seconds: number) => `Wait ${seconds}s`,
  unavailable: "Poking isn't available here",
};

describe("poke gate", () => {
  it("allows only an accepted friend who opted in, is online, unmuted and cooled down", () => {
    expect(
      pokeGate({ contact: contact(true), online: true, muted: false, cooldownMs: 0 }),
    ).toEqual({ allowed: true });
  });

  it("checks, in order, friend, opt-in, online, mute and cooldown", () => {
    expect(
      pokeGate({ contact: null, online: false, muted: true, cooldownMs: 5_000 }),
    ).toEqual({ allowed: false, reason: "not_friend" });
    expect(
      pokeGate({ contact: contact(false), online: false, muted: true, cooldownMs: 5_000 }),
    ).toEqual({ allowed: false, reason: "peer_off" });
    expect(
      pokeGate({ contact: contact(true), online: false, muted: true, cooldownMs: 5_000 }),
    ).toEqual({ allowed: false, reason: "offline" });
    expect(
      pokeGate({ contact: contact(true), online: true, muted: true, cooldownMs: 5_000 }),
    ).toEqual({ allowed: false, reason: "muted" });
    expect(
      pokeGate({ contact: contact(true), online: true, muted: false, cooldownMs: 5_000 }),
    ).toEqual({ allowed: false, reason: "cooldown" });
  });

  it("states the reason inline, including the wait", () => {
    expect(pokeReasonMessage(copy, { allowed: true }, "Aiko", 0)).toBeNull();
    expect(
      pokeReasonMessage(copy, { allowed: false, reason: "peer_off" }, "Aiko", 0),
    ).toBe("Aiko doesn't accept pokes");
    expect(
      pokeReasonMessage(copy, { allowed: false, reason: "offline" }, "Aiko", 0),
    ).toBe("Not online");
    expect(
      pokeReasonMessage(copy, { allowed: false, reason: "muted" }, "Aiko", 0),
    ).toBe("You don't accept pokes from Aiko");
    expect(
      pokeReasonMessage(copy, { allowed: false, reason: "cooldown" }, "Aiko", 12_100),
    ).toBe("Wait 13s");
  });

  it("recognizes only the bare command, and rounds a cooldown up", () => {
    expect(isPokeCommand("/poke")).toBe(true);
    expect(isPokeCommand("  /POKE  ")).toBe(true);
    expect(isPokeCommand("/poke now")).toBe(false);
    expect(isPokeCommand("/pokes")).toBe(false);
    expect(pokeCooldownSeconds(0)).toBe(0);
    expect(pokeCooldownSeconds(1)).toBe(1);
    expect(pokeCooldownSeconds(30_000)).toBe(30);
  });

  it("glows instead of shaking under reduced motion", () => {
    expect(pokeFlashKind(false)).toBe("shake");
    expect(pokeFlashKind(true)).toBe("glow");
  });
});
