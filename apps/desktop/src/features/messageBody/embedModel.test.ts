import { describe, expect, it } from "vitest";

import { createMarkupParser } from "../../shared/ui/composite/messageMarkup/markupParser";
import { collectLinks } from "../../shared/ui/composite/messageMarkup/markupText";

import {
  embedFor,
  LINK_FRAME_ORIGINS,
  LINK_PROVIDERS,
  MAX_EMBEDS,
  planEmbeds,
  providerEmbedUrl,
  twitchParent,
  youtubeEmbedUrl,
  youtubeStart,
  VIDEO_WRAPPER_ORIGIN,
  YOUTUBE_EMBED_ORIGIN,
} from "./embedModel";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

const parser = createMarkupParser();
/** The embeds a message plans. */
const plan = (text: string) => planEmbeds(collectLinks(parser.parse(text)));

describe("which addresses get an embed", () => {
  it("leaves every address that is no YouTube or provider page without an embed", () => {
    for (const address of [
      "https://example.com/",
      "https://example.com/page",
      "https://cdn.example.com/a.png",
      "https://media.example.com/a.mp4",
      "https://media.example.com/audio.mp3",
      "https://x.com/jack",
      "https://github.com/iroh/iroh",
    ]) {
      expect(embedFor(address), address).toBeNull();
    }
  });

  it("shows a YouTube watch, youtu.be or shorts address as a video card", () => {
    const id = "dQw4w9WgXcQ";
    for (const address of [
      `https://www.youtube.com/watch?v=${id}`,
      `https://youtube.com/watch?v=${id}&list=PLx`,
      `https://m.youtube.com/watch?v=${id}`,
      `https://youtu.be/${id}`,
      `https://youtu.be/${id}?si=abc`,
      `https://www.youtube.com/shorts/${id}`,
    ]) {
      expect(embedFor(address), address).toMatchObject({ kind: "youtube", videoId: id });
    }
  });

  it("leaves other YouTube addresses, and look-alike hosts, without an embed", () => {
    for (const address of [
      "https://www.youtube.com/",
      "https://www.youtube.com/watch",
      "https://www.youtube.com/watch?v=short",
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ%22onload",
      "https://www.youtube.com/@channel",
      "https://www.youtube.com/playlist?list=PLx",
      "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
      "https://youtube.com.evil.example/watch?v=dQw4w9WgXcQ",
      "https://notyoutu.be/dQw4w9WgXcQ",
      "https://evil.example/youtu.be/dQw4w9WgXcQ",
    ]) {
      expect(embedFor(address), address).toBeNull();
    }
  });

  it("reads a start time, as seconds or as hours, minutes and seconds", () => {
    expect(youtubeStart("90")).toBe(90);
    expect(youtubeStart("90s")).toBe(90);
    expect(youtubeStart("1m30s")).toBe(90);
    expect(youtubeStart("1h2m3s")).toBe(3_723);
    expect(youtubeStart("2m")).toBe(120);
    for (const bad of [null, "", "0", "abc", "-5", "1x", "99999999", "1.5"]) {
      expect(youtubeStart(bad), String(bad)).toBeNull();
    }
    expect(embedFor("https://youtu.be/dQw4w9WgXcQ?t=42")).toMatchObject({ start: 42 });
    expect(embedFor("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1m5s")).toMatchObject({
      start: 65,
    });
    expect(embedFor("https://youtu.be/dQw4w9WgXcQ")).toMatchObject({ start: null });
  });
});

describe("the player address", () => {
  it("is the privacy-enhanced embed of that video, directly, and nothing else", () => {
    const plan = { kind: "youtube" as const, href: "https://youtu.be/dQw4w9WgXcQ", videoId: "dQw4w9WgXcQ", start: null };
    const address = youtubeEmbedUrl(plan);
    expect(address.startsWith(`${YOUTUBE_EMBED_ORIGIN}/embed/dQw4w9WgXcQ?`)).toBe(true);
    expect(YOUTUBE_EMBED_ORIGIN).toBe("https://www.youtube-nocookie.com");
    expect(new URL(address).origin).toBe(YOUTUBE_EMBED_ORIGIN);
    expect(new URL(address).searchParams.get("autoplay")).toBe("1");
    expect(new URL(address).searchParams.get("start")).toBeNull();
  });

  it("is the yappers.io wrapper page for that video when the wrapper is asked for", () => {
    const address = youtubeEmbedUrl({ kind: "youtube", href: "x", videoId: "dQw4w9WgXcQ", start: null }, true);
    expect(address.startsWith(`${VIDEO_WRAPPER_ORIGIN}/embed/video/?`)).toBe(true);
    expect(VIDEO_WRAPPER_ORIGIN).toBe("https://yappers.io");
    expect(new URL(address).origin).toBe(VIDEO_WRAPPER_ORIGIN);
    expect(new URL(address).searchParams.get("p")).toBe("youtube");
    expect(new URL(address).searchParams.get("id")).toBe("dQw4w9WgXcQ");
  });

  it("starts at the time the address named", () => {
    const address = youtubeEmbedUrl({
      kind: "youtube",
      href: "x",
      videoId: "dQw4w9WgXcQ",
      start: 42,
    });
    expect(new URL(address).searchParams.get("start")).toBe("42");
  });
});

describe("a message's embeds", () => {
  it(`are at most ${MAX_EMBEDS}, in order, each address once`, () => {
    const text = [
      "https://youtu.be/dQw4w9WgXcQ",
      "https://youtu.be/dQw4w9WgXcQ",
      "https://vimeo.com/123456789",
      "https://streamable.com/abcd12",
      "https://soundcloud.com/artist/song",
      "https://www.dailymotion.com/video/x123abc",
    ].join(" ");
    expect(plan(text).map((embed) => embed.href)).toEqual([
      "https://youtu.be/dQw4w9WgXcQ",
      "https://vimeo.com/123456789",
      "https://streamable.com/abcd12",
    ]);
  });

  it("skip an address in angle brackets, which asks for no embed", () => {
    const embeds = plan("<https://youtu.be/dQw4w9WgXcQ> https://vimeo.com/123456789");
    expect(embeds.map((embed) => embed.href)).toEqual(["https://vimeo.com/123456789"]);
  });

  it("skip an address in code, in a code block or in a spoiler", () => {
    expect(plan("`https://youtu.be/dQw4w9WgXcQ`")).toEqual([]);
    expect(plan(["```", "https://youtu.be/dQw4w9WgXcQ", "```"].join("\n"))).toEqual([]);
    expect(plan("||https://youtu.be/dQw4w9WgXcQ||")).toEqual([]);
  });

  it("are none for text with no address or a plain one", () => {
    expect(plan("hello there")).toEqual([]);
    expect(plan("see https://example.com/page")).toEqual([]);
  });
});

describe("the content security policy", () => {
  const config = JSON.parse(
    readFileSync(new URL("../../../src-tauri/tauri.conf.json", import.meta.url), "utf8"),
  ) as { app: { security: Record<"csp" | "devCsp", string> } };

  for (const key of ["csp", "devCsp"] as const) {
    it(`${key} allows only the fixed player origins and keeps remote media and scripts blocked`, () => {
      const directives = config.app.security[key].split(";").map((part) => part.trim());
      expect(directives.filter((part) => part.startsWith("frame-src"))).toEqual([
        `frame-src ${LINK_FRAME_ORIGINS.join(" ")}`,
      ]);
      expect(directives.find((part) => part.startsWith("media-src"))).toBe("media-src 'self' blob:");
      const script = directives.find((part) => part.startsWith("script-src")) ?? "default-src 'self'";
      for (const origin of LINK_FRAME_ORIGINS) expect(script).not.toContain(origin);
    });
  }
});

describe("additional isolated providers", () => {
  const addresses = {
    vimeo: "https://vimeo.com/123456789",
    twitch: "https://www.twitch.tv/videos/12345",
    soundcloud: "https://soundcloud.com/artist/song",
    spotify: "https://open.spotify.com/track/1234567890123456789012",
    streamable: "https://streamable.com/abcd12",
    dailymotion: "https://www.dailymotion.com/video/x123abc_title",
  } as const;

  for (const provider of Object.keys(addresses) as (keyof typeof addresses)[]) {
    it(`recognizes ${provider} and emits only its fixed frame origin`, () => {
      const plan = embedFor(addresses[provider]);
      expect(plan).toMatchObject({ kind: "provider", provider });
      if (plan?.kind !== "provider") throw new Error("missing provider");
      const frame = providerEmbedUrl(plan, "https://tauri.localhost");
      expect(LINK_PROVIDERS[provider].frameOrigins).toContain(new URL(frame!).origin);
      if (provider !== "spotify") expect(frame).toMatch(/auto_play=true|autoplay=(?:1|true)/u);
      expect(embedFor(addresses[provider].replace("https://", "https://attacker@"))).toBeNull();
    });
  }

  it("derives Twitch parent from supported origins and rejects opaque or insecure native origins", () => {
    expect(twitchParent("https://tauri.localhost")).toBe("tauri.localhost");
    expect(twitchParent("http://localhost:1488")).toBe("localhost");
    expect(twitchParent("http://tauri.localhost")).toBeNull();
    expect(twitchParent("tauri://localhost")).toBeNull();
    expect(twitchParent("null")).toBeNull();
    const clip = embedFor("https://clips.twitch.tv/ClipSlug");
    if (clip?.kind !== "provider") throw new Error("missing clip");
    expect(providerEmbedUrl(clip, "tauri://localhost")).toBeNull();
    expect(providerEmbedUrl(clip, "https://tauri.localhost")).toContain("parent=tauri.localhost");
  });

  it("does not recognize provider lookalikes, home pages, injected identifiers or unsupported paths", () => {
    for (const address of ["https://vimeo.com.evil.test/1234", "https://vimeo.com/",
      "https://streamable.com/a%22b", "https://open.spotify.com/user/name",
      "https://www.twitch.tv/videos/not-a-number", "https://dailymotion.com/home"]) {
      expect(embedFor(address), address).toBeNull();
    }
  });
});
