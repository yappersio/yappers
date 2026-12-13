import { expect, it } from "vitest";
import { answerVideoAccess, videoAccess, videoObservation, videoSource, wrapperUrl } from "./videoSource";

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
  expect(videoAccess(session, false, true)).toBe("allow");
  expect(videoAccess(session, false, false)).toBe("ask");
  expect(videoAccess(session, true, true)).toBe("ask");
  answerVideoAccess(session, true);
  expect(videoAccess(session, true, true)).toBe("allow");
  expect(videoAccess({}, true, true)).toBe("ask");
  const denied = {};
  answerVideoAccess(denied, false);
  expect(videoAccess(denied, true, true)).toBe("deny");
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
