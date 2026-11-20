import { describe, expect, it } from "vitest";

import { channelRowSign } from "./channelGlyphModel";

const PLAIN = { ownIcon: false, lockAtEnd: false };

describe("channelRowSign", () => {
  it("is the app mark for an app room, its lock at the end when private, and its own icon above both", () => {
    expect(channelRowSign({ isPrivate: false, readOnly: false, app: true }, PLAIN)).toEqual({
      glyph: "app",
      trailingLock: false,
    });
    expect(channelRowSign({ isPrivate: true, readOnly: true, app: true }, PLAIN)).toEqual({
      glyph: "app",
      trailingLock: true,
    });
    expect(channelRowSign({ isPrivate: false, readOnly: false, app: true }, { ownIcon: true, lockAtEnd: false })).toEqual({
      glyph: "icon",
      trailingLock: false,
    });
  });

  it("is the hash for an open channel, and the megaphone for one the reader only reads", () => {
    expect(channelRowSign({ isPrivate: false, readOnly: false }, PLAIN)).toEqual({
      glyph: "hash",
      trailingLock: false,
    });
    expect(channelRowSign({ isPrivate: false, readOnly: true }, PLAIN)).toEqual({
      glyph: "megaphone",
      trailingLock: false,
    });
  });

  it("is a lock before the name for a private channel, whether or not the reader may write in it", () => {
    for (const readOnly of [false, true]) {
      expect(channelRowSign({ isPrivate: true, readOnly }, PLAIN)).toEqual({
        glyph: "lock",
        trailingLock: false,
      });
    }
  });

  it("leaves Horizon's private channel its sign and puts the lock at the end", () => {
    const horizon = { ownIcon: false, lockAtEnd: true };
    expect(channelRowSign({ isPrivate: true, readOnly: false }, horizon)).toEqual({
      glyph: "hash",
      trailingLock: true,
    });
    expect(channelRowSign({ isPrivate: true, readOnly: true }, horizon)).toEqual({
      glyph: "megaphone",
      trailingLock: true,
    });
    expect(channelRowSign({ isPrivate: false, readOnly: false }, horizon)).toEqual({
      glyph: "hash",
      trailingLock: false,
    });
  });

  it("shows the channel's own icon before the name, in every look, over the hash and the megaphone", () => {
    for (const lockAtEnd of [false, true]) {
      for (const readOnly of [false, true]) {
        expect(
          channelRowSign({ isPrivate: false, readOnly }, { ownIcon: true, lockAtEnd }),
        ).toEqual({ glyph: "icon", trailingLock: false });
      }
    }
  });

  it("moves a private channel's lock to the end when the channel has an icon of its own", () => {
    for (const lockAtEnd of [false, true]) {
      expect(
        channelRowSign({ isPrivate: true, readOnly: false }, { ownIcon: true, lockAtEnd }),
      ).toEqual({ glyph: "icon", trailingLock: true });
    }
  });
});
