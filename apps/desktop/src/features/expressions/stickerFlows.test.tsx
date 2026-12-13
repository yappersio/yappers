import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../bridge/scopedExpressionsBridge", () => ({
  expressionsDelete: vi.fn(() => Promise.resolve()),
  expressionsStickerBytes: vi.fn(),
  expressionsStoreSticker: vi.fn((bytes: Uint8Array) => Promise.resolve({
    stickerId: String(bytes[0]).padStart(64, "0"),
    title: "",
    width: 128,
    height: 128,
    encodedBytes: bytes.length,
  })),
  stickerPackLinkPreview: vi.fn(),
  stickerPackPublish: vi.fn(() => Promise.resolve("e".repeat(64))),
  stickerPackUnpublish: vi.fn(() => Promise.resolve()),
  stickerPackPreview: vi.fn(() => Promise.resolve({ title: "Dots", stickerCount: 3 })),
  stickerPackForget: vi.fn(() => Promise.resolve()),
  stickerPackCopyProgress: vi.fn(() => Promise.resolve({ done: 1, total: 3 })),
  stickerPackCopyCancel: vi.fn(() => Promise.resolve()),
  stickerPackCopy: vi.fn(() => Promise.resolve({
    title: "Dots",
    manifestHash: "c".repeat(64),
    stickers: [{ sticker: { stickerId: "e".repeat(64), title: "Wave", width: 64, height: 64, encodedBytes: 300 }, keywords: "👋🙂" }],
  })),
  stickerPackLinkSticker: vi.fn((_link: string, file: string) => Promise.resolve(new Uint8Array([Number(file[1]) + 1, 0]))),
  stickerPackFileOpen: vi.fn(),
  stickerPackFileSticker: vi.fn((_token: string, file: string) => Promise.resolve(new Uint8Array([Number(file[1]) + 5, 0]))),
  stickerPackFileClose: vi.fn(() => Promise.resolve()),
}));

vi.mock("../../shared/storage/scopedStorage", async (original) => {
  const actual = await original<typeof import("../../shared/storage/scopedStorage")>();
  const data = new Map<string, string>();
  return { ...actual, accountStorage: {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => data.set(key, value),
  } };
});

vi.mock("../../state/session/currentSession", async (original) => ({
  ...await original<typeof import("../../state/session/currentSession")>(),
  currentSessions: { getSnapshot: () => ({ current: () => true }) },
}));
import { currentSessions } from "../../state/session/currentSession";
import { I18nProvider } from "../../i18n/I18nProvider";
import { expressionsDelete, stickerPackPublish, stickerPackFileSticker, type PackLinkPreview } from "../../bridge/scopedExpressionsBridge";
import { emojiKeywords, saveAddedSticker } from "./AddStickerDialog";
import {
  addLinkedPack,
  addPack,
  fileReader,
  ImportPackDialog,
  importPackStep,
  linkHost,
  linkedPackTitle,
  PACK_ARCHIVE_MAX_BYTES,
  readPackFile,
  type ImportPackState,
} from "./ImportPackDialog";
import { packStickers, usePersonalStickers } from "./personalStickerStore";
import { addPublicPack, addReceivedSticker, packCopyStep, StickerInfoDialog } from "./StickerInfoDialog";

const PREVIEW: PackLinkPreview = {
  host: "raw.githubusercontent.com",
  manifest: {
    id: "dots",
    title: [["en", "Dots"], ["tr", "Noktalar"]],
    author: "Someone",
    license: "CC0-1.0",
    cover: null,
    stickers: [
      { file: "s0.webp", title: "Zero", emoji: ["0️⃣"] },
      { file: "s1.webp", title: "One", emoji: [] },
    ],
  },
};

function render(node: React.ReactNode, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>{node}</I18nProvider>);
}

beforeEach(() => {
  usePersonalStickers.setState({ document: { version: 1, packs: [], stickers: [], favourites: [] } });
});

it("keeps a pending publication through same-account picker and settings reloads", async () => {
  vi.useFakeTimers();
  try {
    const store = usePersonalStickers.getState();
    const id = store.createPack("Birds");
    store.add({ id: "b".repeat(64), width: 32, height: 32, encodedBytes: 100, title: "Jay" }, id);
    store.setPackPublic(id, true);
    store.reload();
    store.reload();
    await vi.advanceTimersByTimeAsync(1600);
    expect(stickerPackPublish).toHaveBeenCalledWith(id, "Birds", expect.any(Array));
  } finally { vi.useRealTimers(); }
});

describe("a received sticker's info sheet", () => {
  it("shows the sticker and its title with Add to my stickers", () => {
    const html = render(
      <StickerInfoDialog
        open
        portal={false}
        onClose={() => {}}
        title="Wave"
        source={{ url: "blob:wave", animationMs: null, width: 96, height: 96 }}
      />,
    );
    expect(html).toContain("Wave");
    expect(html).toContain('src="blob:wave"');
    expect(html).toContain("Add to my stickers");
  });

  it("adds the sticker to the default pack with the title it arrived with", async () => {
    const id = await addReceivedSticker(new Uint8Array([7]), "Wave");
    const document = usePersonalStickers.getState().document;
    expect(document.stickers.map((sticker) => [sticker.id, sticker.title])).toEqual([[id, "Wave"]]);
    expect(document.packs[0]?.stickerIds).toEqual([id]);
  });
});

describe("a received sticker from a public pack", () => {
  const PACK = { author: "a".repeat(64), packId: "b".repeat(32), manifest: "c".repeat(64) };
  const SOURCE = { url: "blob:wave", animationMs: null, width: 96, height: 96 };

  it("shows the pack's title, size and author once its manifest is read, and a short id for an unknown author", () => {
    const loading = render(<StickerInfoDialog open portal={false} onClose={() => {}} title="Wave" source={SOURCE} pack={PACK}
      authorName="Ada" />);
    expect(loading).toContain("From a public sticker pack");
    expect(loading).toContain("By Ada");
    expect(loading).toContain("Reading the pack…");
    const ready = render(<StickerInfoDialog open portal={false} onClose={() => {}} title="Wave" source={SOURCE} pack={PACK}
      authorName="Ada" initialPreview={{ kind: "ready", title: "Dots", stickerCount: 3 }} />);
    expect(ready).toContain("Dots");
    expect(ready).toContain("By Ada · 3 stickers");
    const unknown = render(<StickerInfoDialog open portal={false} onClose={() => {}} title="Wave" source={SOURCE} pack={PACK}
      initialPreview={{ kind: "ready", title: "Dots", stickerCount: 1 }} />, "tr");
    expect(unknown).toContain("aaaaaaaa tarafından · 1 çıkartma");
    const offline = render(<StickerInfoDialog open portal={false} onClose={() => {}} title="Wave" source={SOURCE} pack={PACK}
      initialPreview={{ kind: "failed", code: "sticker_pack_owner_offline" }} />);
    expect(offline).toContain("The pack&#x27;s owner is offline");
  });

  it("offers Add pack, shows progress with Cancel while copying, and words an offline owner plainly", () => {
    const idle = render(<StickerInfoDialog open portal={false} onClose={() => {}} title="Wave" source={SOURCE} pack={PACK} />);
    expect(idle).toContain("Add pack");
    const copying = render(<StickerInfoDialog open portal={false} onClose={() => {}} title="Wave" source={SOURCE} pack={PACK}
      initialCopy={{ kind: "copying", done: 1, total: 3 }} />);
    expect(copying).toContain('role="progressbar"');
    expect(copying).toContain("Adding 1 of 3");
    expect(copying).toContain("Cancel");
    const offline = render(<StickerInfoDialog open portal={false} onClose={() => {}} title="Wave" source={SOURCE} pack={PACK}
      initialCopy={{ kind: "failed", code: "sticker_pack_owner_offline" }} />, "tr");
    expect(offline).toContain("Paketin sahibi çevrimdışı");
    const plain = render(<StickerInfoDialog open portal={false} onClose={() => {}} title="Wave" source={SOURCE} />);
    expect(plain).not.toContain("Add pack");
  });

  it("discards a finished copy if its account changed before commit", async () => {
    const session = vi.spyOn(currentSessions, "getSnapshot").mockReturnValue({ current: () => false } as never);
    try {
      const result = await addPublicPack({ ...PACK, sender: null, spaceId: null }, "switched");
      expect(usePersonalStickers.getState().document.packs).toHaveLength(0);
      expect(result).toBeNull();
    } finally { session.mockRestore(); }
  });

  it("repairs an incomplete copy in place on retry", async () => {
    const id = usePersonalStickers.getState().createPack("Dots", { copiedFrom: "c".repeat(64) });
    expect(await addPublicPack({ ...PACK, sender: null, spaceId: null }, "repair")).toBe(id);
    const { packs } = usePersonalStickers.getState().document;
    expect(packs).toHaveLength(1);
    expect(packs[0]?.stickerIds).toEqual(["e".repeat(64)]);
  });

  it("steps through copying and copies the pack into a new pack of the person's own", async () => {
    expect(packCopyStep({ kind: "idle" }, { kind: "start" })).toEqual({ kind: "copying", done: 0, total: 0 });
    const copying = { kind: "copying", done: 0, total: 0 } as const;
    expect(packCopyStep(copying, { kind: "progress", done: 2, total: 5 })).toEqual({ kind: "copying", done: 2, total: 5 });
    expect(packCopyStep({ kind: "idle" }, { kind: "progress", done: 2, total: 5 })).toEqual({ kind: "idle" });
    expect(packCopyStep(copying, { kind: "failed", code: "x_y" })).toEqual({ kind: "failed", code: "x_y" });
    expect(packCopyStep(copying, { kind: "cancel" })).toEqual({ kind: "idle" });
    expect(packCopyStep({ kind: "idle" }, { kind: "failed", code: "x_y" })).toEqual({ kind: "idle" });
    await addPublicPack({ ...PACK, sender: null, spaceId: null }, "cancel", () => false);
    expect(usePersonalStickers.getState().document.packs).toHaveLength(0);
    const changes = vi.fn();
    const unsubscribe = usePersonalStickers.subscribe(changes);
    const packId = await addPublicPack({ ...PACK, sender: null, spaceId: null }, "copy-1");
    unsubscribe();
    expect(changes).toHaveBeenCalledTimes(1);
    const document = usePersonalStickers.getState().document;
    const pack = document.packs.find((entry) => entry.id === packId);
    expect(pack?.title).toBe("Dots");
    expect(pack?.copiedFrom).toBe("c".repeat(64));
    expect(pack && packStickers(document, pack).map((sticker) => [sticker.title, sticker.keywords])).toEqual([["Wave", ["👋", "🙂"]]]);
  });
});

describe("Add sticker", () => {
  it("keeps only emoji as keywords", () => {
    expect(emojiKeywords("🇹🇷1️⃣👨‍👩‍👦")).toEqual(["🇹🇷", "1️⃣", "👨‍👩‍👦"]);
    expect(emojiKeywords("😀".repeat(9))).toHaveLength(8);
    expect(emojiKeywords("cat 🐱 wave 👋🏽 !")).toEqual(["🐱", "👋🏽"]);
  });

  it("saves into a new pack with its title and emoji", () => {
    const packId = saveAddedSticker(
      { stickerId: "d".repeat(64), title: "", width: 96, height: 96, encodedBytes: 900 },
      { newPackName: "Cats" },
      "Paw",
      ["🐾"],
    );
    const document = usePersonalStickers.getState().document;
    const pack = document.packs.find((entry) => entry.id === packId);
    expect(pack?.title).toBe("Cats");
    expect(pack && packStickers(document, pack).map((sticker) => [sticker.title, sticker.keywords])).toEqual([["Paw", ["🐾"]]]);
  });
});

describe("Import pack from link", () => {
  it("steps from the link through the privacy question to the preview and adding", () => {
    let state: ImportPackState = { kind: "link", link: "" };
    state = importPackStep(state, { kind: "submit", ask: false });
    expect(state.kind).toBe("link");
    state = importPackStep(state, { kind: "edit", link: "https://github.com/someone/dots" });
    state = importPackStep(state, { kind: "submit", ask: true });
    expect(state).toEqual({ kind: "privacy", link: "https://github.com/someone/dots", host: "raw.githubusercontent.com" });
    state = importPackStep(state, { kind: "allow" });
    expect(state.kind).toBe("loading");
    state = importPackStep(state, { kind: "previewed", preview: PREVIEW });
    state = importPackStep(state, { kind: "add" });
    state = importPackStep(state, { kind: "progress", done: 1 });
    expect(state).toMatchObject({ kind: "adding", done: 1 });
    expect(importPackStep(state, { kind: "failed", code: "sticker_pack_too_large" }))
      .toEqual({ kind: "error", link: "https://github.com/someone/dots", code: "sticker_pack_too_large" });
    expect(linkHost("https://example.org/p/pack.json")).toBe("example.org");
    expect(linkedPackTitle(PREVIEW, "tr")).toBe("Noktalar");
    expect(linkedPackTitle(PREVIEW, "de")).toBe("Dots");
  });

  it("names the host in privacy mode, previews the pack, and words an error plainly", () => {
    const privacy = render(<ImportPackDialog open portal={false} onClose={() => {}}
      initial={{ kind: "privacy", link: "https://github.com/a/b", host: "raw.githubusercontent.com" }} />);
    expect(privacy).toContain("This contacts raw.githubusercontent.com, which sees your IP address. Continue?");
    const preview = render(<ImportPackDialog open portal={false} onClose={() => {}}
      initial={{ kind: "preview", link: "https://github.com/a/b", preview: PREVIEW }} />, "tr");
    expect(preview).toContain("Noktalar");
    expect(preview).toContain("Someone · CC0-1.0");
    expect(preview).toContain("2 çıkartma");
    expect(preview).toContain("Bu paket eklensin mi?");
    const adding = render(<ImportPackDialog open portal={false} onClose={() => {}}
      initial={{ kind: "adding", link: "https://github.com/a/b", preview: PREVIEW, done: 1 }} />);
    expect(adding).toContain('role="progressbar"');
    expect(adding).toContain("Adding 1 of 2");
    const error = render(<ImportPackDialog open portal={false} onClose={() => {}}
      initial={{ kind: "error", link: "https://x", code: "sticker_pack_not_a_pack" }} />);
    expect(error).toContain("That isn&#x27;t a sticker pack, or its pack.json can&#x27;t be read.");
  });

  it("downloads every sticker into a new pack, and Cancel adds nothing", async () => {
    const progress: number[] = [];
    const result = await addLinkedPack("https://github.com/a/b", PREVIEW, "Dots", (done) => progress.push(done), new AbortController().signal);
    expect(result).toBe("added");
    expect(progress).toEqual([1, 2]);
    const document = usePersonalStickers.getState().document;
    expect(document.packs).toHaveLength(1);
    expect(document.packs[0]).toMatchObject({ title: "Dots", source: "https://github.com/a/b" });
    expect(packStickers(document, document.packs[0]!).map((sticker) => sticker.title)).toEqual(["Zero", "One"]);

    usePersonalStickers.setState({ document: { version: 1, packs: [], stickers: [], favourites: [] } });
    const cancelled = new AbortController();
    cancelled.abort();
    expect(await addLinkedPack("https://github.com/a/b", PREVIEW, "Dots", () => {}, cancelled.signal)).toBe("cancelled");
    expect(usePersonalStickers.getState().document.packs).toEqual([]);
  });

  it("offers a pack file in file mode, with the same preview and confirm", () => {
    const pick = render(<ImportPackDialog open portal={false} onClose={() => {}} from="file" />);
    expect(pick).toContain("Import a sticker pack");
    expect(pick).toContain("Choose a pack file");
    expect(pick).toContain('accept=".zip,application/zip"');
    expect(pick).not.toContain("https://github.com/");
    const failed = render(<ImportPackDialog open portal={false} onClose={() => {}} from="file"
      initial={{ kind: "error", link: "party.zip", code: "sticker_pack_unsafe" }} />);
    expect(failed).toContain("Choose a pack file");
    expect(failed).toContain("That pack points at something unsafe");
    const preview = render(<ImportPackDialog open portal={false} onClose={() => {}} from="file"
      initial={{ kind: "preview", link: "party.zip", preview: { host: "", manifest: PREVIEW.manifest } }} />);
    expect(preview).toContain("Add this pack?");
  });

  it("refuses an oversized pack file before reading it", async () => {
    const unread = vi.fn(() => Promise.resolve(new ArrayBuffer(1)));
    await expect(readPackFile({ size: PACK_ARCHIVE_MAX_BYTES + 1, arrayBuffer: unread }))
      .rejects.toMatchObject({ code: "sticker_pack_too_large" });
    expect(unread).not.toHaveBeenCalled();
    await expect(readPackFile({ size: PACK_ARCHIVE_MAX_BYTES, arrayBuffer: unread })).resolves.toHaveLength(1);
  });

  it("adds a pack file's stickers through the same path, and a failed read leaves nothing", async () => {
    const result = await addPack(fileReader("t1"), PREVIEW, "Dots", () => {}, new AbortController().signal);
    expect(result).toBe("added");
    expect(stickerPackFileSticker).toHaveBeenCalledWith("t1", "s0.webp");
    const document = usePersonalStickers.getState().document;
    expect(document.packs).toHaveLength(1);
    expect(document.packs[0]!.title).toBe("Dots");
    expect(document.packs[0]!.source).toBeUndefined();
    expect(packStickers(document, document.packs[0]!).map((sticker) => sticker.title)).toEqual(["Zero", "One"]);

    usePersonalStickers.setState({ document: { version: 1, packs: [], stickers: [], favourites: [] } });
    vi.mocked(expressionsDelete).mockClear();
    const failing = (file: string) => file === "s1.webp"
      ? Promise.reject(new Error("sticker_pack_too_large"))
      : Promise.resolve(new Uint8Array([9, 0]));
    await expect(addPack(failing, PREVIEW, "Dots", () => {}, new AbortController().signal)).rejects.toThrow();
    expect(usePersonalStickers.getState().document.packs).toEqual([]);
    expect(expressionsDelete).toHaveBeenCalled();
  });
});
