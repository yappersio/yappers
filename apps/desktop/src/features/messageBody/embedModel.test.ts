import { describe, expect, it } from "vitest";

import { createMarkupParser } from "../../shared/ui/composite/messageMarkup/markupParser";
import { collectLinks } from "../../shared/ui/composite/messageMarkup/markupText";

import {
  embedFileName,
  embedFor,
  imageFailure,
  LINK_FRAME_ORIGINS,
  LINK_PROVIDERS,
  MAX_EMBEDS,
  planEmbeds,
  providerEmbedUrl,
  twitchParent,
  youtubeEmbedUrl,
  youtubeStart,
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
  it("shows an image address by its extension, in any case and with a query", () => {
    for (const address of [
      "https://cdn.example.com/a.png",
      "https://cdn.example.com/a.JPG",
      "https://cdn.example.com/dir/a.jpeg?size=large#frag",
      "https://cdn.example.com/a.gif",
      "https://cdn.example.com/a.webp",
    ]) {
      expect(embedFor(address), address).toMatchObject({ kind: "image" });
    }
    expect(embedFor("https://cdn.example.com/My%20Photo.png")).toEqual({
      kind: "image",
      href: "https://cdn.example.com/My%20Photo.png",
      fileName: "My Photo.png",
    });
  });

  it("leaves an address with no image or video extension without an embed", () => {
    for (const address of [
      "https://example.com/",
      "https://example.com/page",
      "https://example.com/photo",
      "https://example.com/photo.png.html",
      "https://example.com/a.svg",
      "https://example.com/a.avif",
      "https://example.com/a.pdf",
      "https://example.com/png",
    ]) {
      expect(embedFor(address), address).toBeNull();
    }
  });

  it("shows a direct .mp4 or .webm address as a card with its file name and site", () => {
    expect(embedFor("https://media.example.com/clips/harbour.MP4?dl=0")).toEqual({
      kind: "video",
      href: "https://media.example.com/clips/harbour.MP4?dl=0",
      fileName: "harbour.MP4",
      host: "media.example.com",
    });
    expect(embedFor("https://media.example.com/a.webm")).toMatchObject({ kind: "video" });
    expect(embedFor("https://media.example.com/a.mkv")).toBeNull();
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

  it("shows a trusted page as a title-and-poster card (#147)", () => {
    expect(embedFor("https://x.com/jack")).toEqual({
      kind: "link",
      href: "https://x.com/jack",
      site: "X",
    });
    expect(embedFor("https://twitter.com/jack/status/1")).toMatchObject({ kind: "link", site: "X" });
    expect(embedFor("https://github.com/iroh/iroh")).toMatchObject({ kind: "link", site: "GitHub" });
    expect(embedFor("https://en.wikipedia.org/wiki/Rust")).toMatchObject({
      kind: "link",
      site: "Wikipedia",
    });
    // The owner's exact report: an x.com link is no longer bare text.
    expect(plan("see https://x.com/jack")[0]).toMatchObject({ kind: "link", site: "X" });
  });

  it("keeps untrusted, insecure and look-alike pages as plain links", () => {
    for (const address of [
      "https://example.com/page",
      "http://x.com/jack",
      "https://x.com.evil.example/jack",
      "https://notwikipedia.org/wiki/Rust",
      "https://user@x.com/jack",
      "https://x.com:8443/jack",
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
  it("is the privacy-enhanced embed of that video and nothing else", () => {
    const address = youtubeEmbedUrl({
      kind: "youtube",
      href: "https://youtu.be/dQw4w9WgXcQ",
      videoId: "dQw4w9WgXcQ",
      start: null,
    });
    expect(address.startsWith(`${YOUTUBE_EMBED_ORIGIN}/embed/dQw4w9WgXcQ?`)).toBe(true);
    expect(YOUTUBE_EMBED_ORIGIN).toBe("https://www.youtube-nocookie.com");
    expect(new URL(address).origin).toBe(YOUTUBE_EMBED_ORIGIN);
    expect(new URL(address).searchParams.get("autoplay")).toBe("1");
    expect(new URL(address).searchParams.get("start")).toBeNull();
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
      "https://a.example/one.png",
      "https://a.example/one.png",
      "https://a.example/two.jpg",
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      "https://a.example/three.gif",
      "https://a.example/four.webp",
    ].join(" ");
    expect(plan(text).map((embed) => embed.kind)).toEqual(["image", "image", "youtube"]);
    expect(plan(text).map((embed) => embed.href)).toEqual([
      "https://a.example/one.png",
      "https://a.example/two.jpg",
      "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
    ]);
  });

  it("skip an address in angle brackets, which asks for no preview", () => {
    const embeds = plan("<https://a.example/one.png> https://a.example/two.png");
    expect(embeds.map((embed) => embed.href)).toEqual(["https://a.example/two.png"]);
  });

  it("skip an address in code, in a code block or in a spoiler", () => {
    expect(plan("`https://a.example/one.png`")).toEqual([]);
    expect(plan(["```", "https://a.example/one.png", "```"].join("\n"))).toEqual([]);
    expect(plan("||https://a.example/one.png||")).toEqual([]);
  });

  it("are none for text with no address", () => {
    expect(plan("hello there")).toEqual([]);
    expect(plan("see https://example.com/page")).toEqual([]);
  });

  it("do not count a plain address against the limit", () => {
    const plain = ["a", "b", "c"].map((name) => `https://example.com/${name}`);
    const text = [...plain, "https://a.example/x.png"].join(" ");
    expect(plan(text)).toHaveLength(1);
  });
});

describe("naming an embed's file", () => {
  it("decodes the last path part, drops control and direction marks, and falls back to the host", () => {
    const cafe = new URL("https://cdn.example.com/dir/caf%C3%A9.png");
    expect(embedFileName(cafe)).toBe("caf\u{e9}.png");
    expect(embedFileName(new URL("https://cdn.example.com/a%E2%80%AEgnp.exe"))).toBe("agnp.exe");
    expect(embedFileName(new URL("https://cdn.example.com/"))).toBe("cdn.example.com");
    expect(embedFileName(new URL("https://cdn.example.com/bad%zz.png"))).toBe("bad%zz.png");
    const long = new URL(`https://cdn.example.com/${"a".repeat(300)}.png`);
    expect(embedFileName(long).length).toBeLessThanOrEqual(120);
  });
});

describe("what a failed image says", () => {
  it("says nothing for an address that is no image, a local address or no address", () => {
    for (const code of [
      "link_image_not_an_image",
      "link_image_private_address",
      "link_image_invalid_url",
      "link_previews_off",
      "link_preview_rate_limited",
    ]) {
      expect(imageFailure(code), code).toBeNull();
    }
  });

  it("says what went wrong, with Try again only where trying again can help", () => {
    expect(imageFailure("link_image_too_large")).toEqual({ note: "tooLarge", retry: false });
    expect(imageFailure("link_image_too_many_redirects")).toEqual({ note: "failed", retry: false });
    expect(imageFailure("link_image_unavailable")).toEqual({ note: "unavailable", retry: true });
    expect(imageFailure("link_image_http_status")).toEqual({ note: "unavailable", retry: true });
    expect(imageFailure("anything_else")).toEqual({ note: "unavailable", retry: true });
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

  it("supports direct mp3 and ogg but does not classify arbitrary pages as media", () => {
    expect(embedFor("https://media.example.com/audio.MP3?x=1")).toMatchObject({ kind: "audio" });
    expect(embedFor("https://media.example.com/audio.ogg")).toMatchObject({ kind: "audio" });
    expect(embedFor("https://media.example.com/audio.ogg.html")).toBeNull();
  });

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
