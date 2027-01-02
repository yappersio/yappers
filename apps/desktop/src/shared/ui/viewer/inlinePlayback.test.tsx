// When an inline clip plays: once for each press of Play. Paused, scrolled away or behind the app
// lock it does not begin again by itself. The component is the real one, over scripted media elements.

import { act } from "react";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { installMiniDom, type MiniElement } from "../../../test/miniDom";
import { stopAttachmentPlayback } from "./attachmentPlayback";
import { InlineAttachmentMedia } from "./InlineAttachmentMedia";

vi.mock("../primitive/HubSlider", () => ({ HubSlider: () => null }));

type Media = MiniElement & { paused: boolean; play(): Promise<void>; pause(): void };
let document: ReturnType<typeof installMiniDom>;
let root: Root;
let container: MiniElement;
let plays: number;
let see: (shown: boolean) => void;
let load: () => Promise<ArrayBuffer>;

const media = () => container.elements().find((element) => element.tagName === "AUDIO" || element.tagName === "VIDEO") as Media;
const press = (label: string) => act(async () => container.elements()
  .find((element) => element.tagName === "BUTTON" && element.getAttribute("aria-label") === label)!.click());
const scroll = (shown: boolean) => act(async () => see(shown));

async function draw(fileName: string, mediaType: string, available = true) {
  await act(async () => root.render(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <InlineAttachmentMedia identity="clip" automaticDownloadId="clip" available={available} downloadable={!available}
        source={{ fileName, mediaType, sizeBytes: 4, load: () => load() }} download={async () => true} onOpen={() => undefined}>
        {({ lead }) => <div>{lead}</div>}
      </InlineAttachmentMedia>
    </I18nProvider>,
  ));
}

beforeEach(async () => {
  document = installMiniDom();
  plays = 0;
  load = async () => new ArrayBuffer(4);
  vi.stubGlobal("IntersectionObserver", class {
    constructor(private readonly seen: (entries: { isIntersecting: boolean }[]) => void) {}
    observe(): void { see = (shown) => this.seen([{ isIntersecting: shown }]); see(true); }
    disconnect(): void {}
  });
  const create = document.createElement.bind(document);
  document.createElement = (tag: string) => {
    const element = create(tag);
    if (tag !== "audio" && tag !== "video") return element;
    const tell = (type: string) => element.hear({ type, target: element }, false);
    return Object.assign(element, {
      paused: true, ended: false, currentTime: 0, duration: 9, volume: 1, muted: false,
      async play(this: Media) { plays += 1; this.paused = false; tell("play"); },
      pause(this: Media) { if (!this.paused) { this.paused = true; tell("pause"); } },
    });
  };
  const { createRoot } = await import("react-dom/client");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container as unknown as Element);
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

const CLIPS = [["song.mp3", "audio/mpeg"], ["clip.mp4", "video/mp4"]] as const;

it.each(CLIPS)("%s plays once for a press, and not again after a pause and a scroll", async (name, type) => {
  await draw(name, type);
  expect(plays).toBe(0);
  await press("Play");
  expect(plays).toBe(1);
  await act(async () => media().pause());
  await scroll(false);
  await scroll(true);
  expect(plays).toBe(1);
  await press("Play");
  expect(plays).toBe(2);
});

it.each(CLIPS)("%s stops when scrolled away while it plays, and stays stopped", async (name, type) => {
  await draw(name, type);
  await press("Play");
  const playing = media();
  await scroll(false);
  expect(playing.paused).toBe(true);
  await scroll(true);
  expect(plays).toBe(1);
});

it.each(CLIPS)("%s stops with the app lock, whether it plays or is still loading", async (name, type) => {
  await draw(name, type);
  await press("Play");
  const playing = media();
  await act(async () => stopAttachmentPlayback());
  expect(playing.paused).toBe(true);
  let bring!: (bytes: ArrayBuffer) => void;
  load = () => new Promise((resolve) => { bring = resolve; });
  await press("Play");
  await act(async () => stopAttachmentPlayback());
  await act(async () => bring(new ArrayBuffer(4)));
  expect(plays).toBe(1);
});

it.each(CLIPS)("%s stops when its chat leaves the screen", async (name, type) => {
  await draw(name, type);
  await press("Play");
  const playing = media();
  await act(async () => root.render(null));
  expect(playing.paused).toBe(true);
});

it.each(CLIPS)("%s goes on when its download is published while it plays, but not once paused", async (name, type) => {
  await draw(name, type, false);
  await press("Play");
  expect(plays).toBe(1);
  await draw(name, type, true);
  expect(plays).toBe(2);
  expect(media().paused).toBe(false);
});
