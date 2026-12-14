import { expect, it } from "vitest";
import { answerVideoAccess, videoAccess, videoAccessKey, videoObservation, videoSource, wrapperUrl } from "./videoSource";

it.each([
  ["https://youtube.com/watch?v=dQw4w9WgXcQ&autoplay=1", "youtube", "dQw4w9WgXcQ"],
  ["https://youtu.be/dQw4w9WgXcQ", "youtube", "dQw4w9WgXcQ"],
  ["https://vimeo.com/123", "vimeo", "123"],
  ["https://www.twitch.tv/videos/123", "twitch", "123"],
  ["https://clips.twitch.tv/My-Clip", "clip", "My-Clip"],
  ["https://www.twitch.tv/name/clip/My-Clip", "clip", "My-Clip"],
  ["https://media.example.org/film.mp4?sig=a", "direct", "https://media.example.org/film.mp4?sig=a"],
  ["https://cdn.example.org/m.webm", "direct", "https://cdn.example.org/m.webm"],
])("selects only the video resource for %s", (href, kind, source) => {
  const plan = videoSource(href);
  expect(plan).toEqual({ kind, source });
  expect(wrapperUrl(plan!.kind)).toBe("https://yappers.io/embed/video/?p=watch&kind=" + kind);
});

it("rejects unsafe sources, live channels and unrelated chat providers", () => {
  for (const href of [
    "http://youtu.be/dQw4w9WgXcQ", "https://user:pw@media.example/a.mp4", "file:///a.mp4",
    "https://twitch.tv/livechannel", "https://example.org/file?x=.webm", "https://127.1/a.mp4",
    "https://[::1]/a.mp4", "https://localhost/a.mp4", "https://dev.internal/a.mp4", "https://a.local/a.mp4",
    "https://fake.youtube.com/watch?v=dQw4w9WgXcQ", "https://x.org:9443/file.mp4", "data:text/html,abc",
    "https://streamable.com/abc", "https://a.example/" + "a".repeat(2100) + ".mp4",
  ]) expect(videoSource(href), href).toBeNull();
});

it("standard entry consent never grants the private session and switching sessions forgets it", () => {
  const session = {};
  const key = videoAccessKey("bundle-a", { kind: "youtube", source: "abc" });
  expect(videoAccess(session, key, false, true)).toBe("allow");
  expect(videoAccess(session, key, false, false)).toBe("ask");
  expect(videoAccess(session, key, true, true)).toBe("ask");
  answerVideoAccess(session, key, true, true);
  expect(videoAccess(session, key, true, true)).toBe("allow");
  expect(videoAccess({}, key, true, true)).toBe("ask");
  const denied = {};
  answerVideoAccess(denied, key, false, true);
  expect(videoAccess(denied, key, true, true)).toBe("deny");
});

// 0.0.3 review P1: one Allow used to open video for every Yapp and every host for the session.
it("an allow covers one Yapp, one direct host and only the mode it was given in", () => {
  const session = {};
  const direct = (href: string) => videoSource(href)!;
  const friend = videoAccessKey("friend-bundle", direct("https://cdn.friend.example/watch.mp4"));
  answerVideoAccess(session, friend, true, true);
  expect(videoAccess(session, friend, true, false)).toBe("allow");
  // Another Yapp naming the same host asks again.
  expect(videoAccess(session, videoAccessKey("stranger-bundle", direct("https://cdn.friend.example/watch.mp4")), true, false)).toBe("ask");
  // The same Yapp naming another host asks again.
  expect(videoAccess(session, videoAccessKey("friend-bundle", direct("https://attacker.example/x.mp4")), true, false)).toBe("ask");
  // An allow given in Standard mode asks again once Privacy mode is on.
  const standard = {};
  answerVideoAccess(standard, friend, true, false);
  expect(videoAccess(standard, friend, false, false)).toBe("allow");
  expect(videoAccess(standard, friend, true, false)).toBe("ask");
});

it("requires the exact frame and origin and only returns bounded playback facts", () => {
  const frame = {} as Window;
  const data = { type: "watch-state", phase: "playing", position: 3, duration: 50, rate: 1,
    seekable: true, adjustable: true, secret: "never expose" };
  const event = { source: frame, origin: "https://yappers.io", data } as MessageEvent;
  expect(videoObservation(event, frame)).not.toHaveProperty("secret");
  expect(videoObservation(event, frame)?.position).toBe(3);
  expect(videoObservation(event, {} as Window)).toBeNull();
  expect(videoObservation({ ...event, origin: "https://yappers.io.evil" }, frame)).toBeNull();
  for (const patch of [{ position: Infinity }, { phase: "navigate" }, { duration: -1 }, { rate: 100 }]) {
    expect(videoObservation({ ...event, data: { ...data, ...patch } }, frame)).toBeNull();
  }
});
