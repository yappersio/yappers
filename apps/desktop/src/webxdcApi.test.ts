import { describe, expect, it, vi } from "vitest";
import source from "../src-tauri/src/webxdc/webxdc.js?raw";

type Delivered = { serial: number };

type ChatMessage = {
  text?: string;
  file?: { name?: string; blob?: Blob; base64?: string; plainText?: string };
};

type Page = {
  webxdc: {
    yappers: Record<string, unknown>;
    setUpdateListener: (
      callback: (update: Delivered) => void,
      serial?: number,
    ) => Promise<void>;
    sendToChat: (message: ChatMessage) => Promise<void>;
    importFiles: (filter?: {
      mimeTypes?: string[];
      extensions?: string[];
      multiple?: boolean;
    }) => Promise<unknown[]>;
  };
  __webxdcReceiveUpdate: (update: Delivered) => void;
  __webxdcSendToChatResult: (id: string, error: string | null) => void;
  __webxdcImportFilesResult: (id: string, files: unknown) => void;
};

/** The page, and every bridge message it posted (parsed). */
function load(linkVideo = false): { page: Page; posted: unknown[] } {
  const posted: unknown[] = [];
  const window = {
    __WEBXDC_INITIAL__: {
      linkVideo,
      selfAddr: "a".repeat(64),
      selfName: "me",
      context: "dm",
      canWrite: true,
      local: {},
      storageQuotaBytes: 5 * 1024 * 1024,
    },
    ipc: { postMessage: (text: string) => posted.push(JSON.parse(text)) },
  };
  // The host serves this exact file to the app view; the page scope is the
  // only global the script expects.
  new Function("window", source)(window);
  return { page: window as unknown as Page, posted };
}

it("only declared Yapps can use playback and old loads cannot deliver state", () => {
  expect(load().page.webxdc.yappers).not.toHaveProperty("linkVideo");
  const { page, posted } = load(true);
  const api = (page.webxdc.yappers as unknown as { linkVideo: {
    load(url: string): number; play(): void; pause(): void; seek(n: number): void;
    setRate(n: number): void; close(): void; onState(fn: () => void): () => void;
  } }).linkVideo;
  const receive = (page as unknown as { __webxdcVideo(event: object): void }).__webxdcVideo;
  const seen = vi.fn();
  const stop = api.onState(seen);
  const first = api.load("https://example.org/first.mp4");
  const id = api.load("https://example.org/film.webm");
  api.seek(60);
  api.play();
  expect(posted).toHaveLength(1);
  receive({ type: "ready" });
  api.pause();
  api.setRate(1.5);
  expect(posted.slice(1)).toEqual(["load", "seek", "play", "pause", "rate"].map((action) =>
    expect.objectContaining({ type: "link-video", id, command: expect.objectContaining({ action }) })));
  expect(() => api.seek(Infinity)).toThrow();
  expect(() => api.setRate(-1)).toThrow();
  receive({ type: "state", id: first });
  receive({ type: "state", id });
  stop();
  receive({ type: "state", id });
  expect(seen).toHaveBeenCalledOnce();
  api.close();
});

const settle = () => new Promise((resolve) => setTimeout(resolve, 10));

/** What the host does for a replay request: deliver the stored tail in order. */
function deliver(page: Page, serials: number[]): void {
  for (const serial of serials) page.__webxdcReceiveUpdate({ serial });
}

describe("webxdc.sendToChat and webxdc.importFiles", () => {
  it("posts one text draft and resolves when the host placed it", async () => {
    const { page, posted } = load();
    const promise = page.webxdc.sendToChat({ text: "hello" });
    const message = posted[0] as { id: string; type: string; text: string };
    expect(message.type).toBe("send-to-chat");
    expect(message.text).toBe("hello");
    page.__webxdcSendToChatResult(message.id, null);
    await expect(promise).resolves.toBeUndefined();
  });

  it("sends a plain-text file as base64 pieces", async () => {
    const { page, posted } = load();
    const promise = page.webxdc.sendToChat({
      text: "a file",
      file: { name: "hello.txt", plainText: "hello" },
    });
    const message = posted[0] as { id: string; name: string; size: number; data: string };
    expect(message.name).toBe("hello.txt");
    expect(message.size).toBe(5);
    expect(message.data).toBe(btoa("hello"));
    page.__webxdcSendToChatResult(message.id, null);
    await expect(promise).resolves.toBeUndefined();
  });

  it("rejects an invalid file instead of posting it", async () => {
    const { page, posted } = load();
    await expect(
      page.webxdc.sendToChat({ file: { name: "empty.txt" } }),
    ).rejects.toThrow("exactly one");
    await expect(page.webxdc.sendToChat({ text: "" })).rejects.toThrow("needs text");
    expect(posted).toEqual([]);
  });

  it("asks for filtered files and resolves an empty array when the picker is cancelled", async () => {
    const { page, posted } = load();
    const promise = page.webxdc.importFiles({
      extensions: [".ics"],
      mimeTypes: ["text/calendar"],
      multiple: true,
    });
    const message = posted[0] as {
      id: string;
      type: string;
      extensions: string[];
      mimeTypes: string[];
      multiple: boolean;
    };
    expect(message.type).toBe("import-files");
    expect(message.extensions).toEqual([".ics"]);
    expect(message.mimeTypes).toEqual(["text/calendar"]);
    expect(message.multiple).toBe(true);
    page.__webxdcImportFilesResult(message.id, []);
    await expect(promise).resolves.toEqual([]);
  });

  it("rejects an invalid filter before asking the host", async () => {
    const { page, posted } = load();
    await expect(page.webxdc.importFiles({ extensions: ["ics"] })).rejects.toThrow(
      "extension",
    );
    expect(posted).toEqual([]);
  });
});

describe("webxdc update delivery (snapshot plus tail)", () => {
  it("asks the host for every stored update when the listener passes no serial", async () => {
    const { page, posted } = load();
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update));
    expect(posted).toEqual([{ type: "replay", after: 0 }]);
    deliver(page, [1, 2, 3]);
    await settle();

    expect(seen.map((update) => update.serial)).toEqual([1, 2, 3]);
  });

  it("asks only for the tail after the serial an app saved with its own snapshot", async () => {
    const { page, posted } = load();
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update), 2);
    expect(posted).toEqual([{ type: "replay", after: 2 }]);
    deliver(page, [3, 4]);
    await settle();

    expect(seen.map((update) => update.serial)).toEqual([3, 4]);
  });

  it("keeps a delivery that arrives during the listener's flush after it", async () => {
    const { page } = load();
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update));
    deliver(page, [1, 2]);
    await settle();

    expect(seen.map((update) => update.serial)).toEqual([1, 2]);
  });

  it("delivers an update it already received once", async () => {
    const { page } = load();
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update));
    await settle();
    deliver(page, [1, 2, 2, 3, 3]);

    expect(seen.map((update) => update.serial)).toEqual([1, 2, 3]);
  });

  it("asks the host once and replays from what it received when the listener is set again", async () => {
    const { page, posted } = load();
    await page.webxdc.setUpdateListener(() => {});
    deliver(page, [1, 2]);
    await settle();
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update), 0);
    await settle();

    expect(posted).toEqual([{ type: "replay", after: 0 }]);
    expect(seen.map((update) => update.serial)).toEqual([1, 2]);
  });
});

describe("the host watchdog's heartbeat", () => {
  it("beats at once and then every second, on a timer taken before the app's code runs", () => {
    const posted: unknown[] = [];
    const timers: Array<() => void> = [];
    const window = {
      __WEBXDC_INITIAL__: {
        selfAddr: "a".repeat(64), selfName: "me", context: "dm", canWrite: true, local: {},
        storageQuotaBytes: 5 * 1024 * 1024,
      },
      ipc: { postMessage: (text: string) => posted.push(JSON.parse(text)) },
      setInterval: (callback: () => void, ms: number) => {
        expect(ms).toBe(1000);
        timers.push(callback);
        return 1;
      },
    };
    new Function("window", source)(window);
    expect(posted).toEqual([{ type: "heartbeat" }]);
    // The app replacing the timer afterwards changes nothing: the host already holds its own.
    (window as { setInterval: unknown }).setInterval = () => 0;
    timers[0]!();
    expect(posted).toEqual([{ type: "heartbeat" }, { type: "heartbeat" }]);
  });

  // Final audit 2026-12-10: the app hears its share is nearly full before any update is refused,
  // and full after, and a checkpoint posts as one so the host releases the device's older rows.
  it("tells the app how full its share is and sends checkpoints", () => {
    const { page, posted } = load();
    type Yappers = {
      storageFull: boolean;
      storage: string;
      onStorageChange: (listener: (state: string) => void) => () => void;
      sendCheckpoint: (update: unknown, description?: string) => void;
    };
    const yappers = (page.webxdc as unknown as { yappers: Yappers }).yappers;
    const tell = (page as unknown as { __webxdcStorageState: (state: string) => void })
      .__webxdcStorageState;
    const heard: string[] = [];
    const stop = yappers.onStorageChange((state) => heard.push(state));
    expect(yappers.storage).toBe("open");
    expect(yappers.storageFull).toBe(false);
    tell("nearly_full");
    expect(yappers.storage).toBe("nearly_full");
    expect(yappers.storageFull).toBe(false);
    tell("full");
    expect(yappers.storageFull).toBe(true);
    tell("not a state");
    expect(yappers.storage).toBe("full");
    stop();
    tell("open");
    expect(yappers.storage).toBe("open");
    expect(heard).toEqual(["nearly_full", "full"]);

    yappers.sendCheckpoint({ whole: [1, 2] }, "saved");
    (page.webxdc as unknown as { sendUpdate: (update: unknown) => void }).sendUpdate({ add: 3 });
    expect(posted).toEqual([
      { type: "send-update", payload: { whole: [1, 2] }, summary: "saved", checkpoint: true },
      { type: "send-update", payload: { add: 3 }, summary: "" },
    ]);
  });

  it("reports a non-idle page and refuses a reclaim lock when an edit lands after the snapshot", () => {
    vi.useFakeTimers();
    try {
      const { page, posted } = load();
      type Reclaim = {
        sendUpdate(update: unknown): void;
        __webxdcReclaimSnapshot(id: string): void;
        __webxdcReclaimLock(id: string, edits: number): void;
        __webxdcReclaimCancel(id: string): void;
      };
      const api = page.webxdc as unknown as { sendUpdate(update: unknown): void };
      const hooks = page as unknown as Reclaim;
      for (let index = 0; index < 25; index += 1) api.sendUpdate({ n: index });
      hooks.__webxdcReclaimSnapshot("r1");
      expect(posted.at(-1)).toEqual({
        type: "reclaim-state", id: "r1", idle: false, locked: false, edits: 25, posted: 20,
      });
      // Accepted after the snapshot: the lock at edit 25 must refuse and keep this edit queued.
      api.sendUpdate({ n: 25 });
      posted.length = 0;
      hooks.__webxdcReclaimLock("r1", 25);
      expect(posted.at(-1)).toEqual({
        type: "reclaim-state", id: "r1", idle: false, locked: false, edits: 26, posted: 20,
      });
      vi.advanceTimersByTime(6 * 1100);
      const sent = posted.filter((item) => (item as { type: string }).type === "send-update") as
        { payload: { n: number } }[];
      expect(sent.map((item) => item.payload.n)).toEqual([20, 21, 22, 23, 24, 25]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("locks only an empty queue and refuses edits until the host cancels or closes", () => {
    const first = load();
    const firstHooks = first.page as unknown as {
      __webxdcReclaimSnapshot(id: string): void;
      __webxdcReclaimLock(id: string, edits: number): void;
    };
    firstHooks.__webxdcReclaimSnapshot("r2");
    expect(first.posted.at(-1)).toEqual({
      type: "reclaim-state", id: "r2", idle: true, locked: false, edits: 0, posted: 0,
    });
    const firstApi = first.page.webxdc as unknown as { sendUpdate(update: unknown): void };
    firstApi.sendUpdate({ n: 1 });
    firstHooks.__webxdcReclaimLock("r2", 0);
    expect(first.posted.at(-1)).toEqual({
      type: "reclaim-state", id: "r2", idle: false, locked: false, edits: 1, posted: 1,
    });

    const { page, posted } = load();
    const hooks = page as unknown as {
      __webxdcReclaimSnapshot(id: string): void;
      __webxdcReclaimLock(id: string, edits: number): void;
      __webxdcReclaimCancel(id: string): void;
    };
    const api = page.webxdc as unknown as { sendUpdate(update: unknown): void };
    hooks.__webxdcReclaimSnapshot("r3");
    hooks.__webxdcReclaimLock("r3", 0);
    expect(posted.at(-1)).toEqual({
      type: "reclaim-state", id: "r3", idle: true, locked: true, edits: 0, posted: 0,
    });
    expect(() => api.sendUpdate({ n: 2 })).toThrow(/closing/);
    expect(posted.filter((item) => (item as { type: string }).type === "send-update")).toHaveLength(0);
    hooks.__webxdcReclaimCancel("r3");
    api.sendUpdate({ n: 3 });
    expect(posted.filter((item) => (item as { type: string }).type === "send-update")).toEqual([
      { type: "send-update", payload: { n: 3 }, summary: "" },
    ]);
  });

  it("keeps a joined realtime channel through a late refused resume and clears it on explicit leave", async () => {
    const { page, posted } = load();
    type Channel = {
      joined: Promise<void>;
      setListener(listener: (bytes: Uint8Array) => void): void;
      send(bytes: Uint8Array): void;
      leave(): void;
    };
    const api = page.webxdc as unknown as { joinRealtimeChannel(): Channel };
    const host = page as unknown as {
      __webxdcRealtimeJoined(reason: string | null): void;
      __webxdcReceiveRealtime(data: string): void;
    };
    const channel = api.joinRealtimeChannel();
    expect(posted.at(-1)).toEqual({ type: "realtime-join" });
    host.__webxdcRealtimeJoined(null);
    await channel.joined;
    // A refused native resume after the promise settled keeps the joined page state; the
    // native side keeps its paused intent and retries on the next show.
    host.__webxdcRealtimeJoined("busy");
    const seen: number[][] = [];
    channel.setListener((bytes) => seen.push(Array.from(bytes)));
    host.__webxdcReceiveRealtime(btoa("hi"));
    expect(seen).toEqual([[104, 105]]);
    posted.length = 0;
    channel.send(Uint8Array.of(1));
    expect(posted).toEqual([{ type: "realtime-send", data: "AQ==" }]);
    channel.leave();
    expect(posted.at(-1)).toEqual({ type: "realtime-leave" });
    expect(() => api.joinRealtimeChannel()).not.toThrow();

    const refused = api.joinRealtimeChannel();
    host.__webxdcRealtimeJoined("busy");
    await expect(refused.joined).rejects.toMatchObject({ reason: "busy" });
    expect(() => api.joinRealtimeChannel()).not.toThrow();
  });

  // Hostile audit YI-1: the frozen extension still lets the app hand the host its export, and
  // the host's call posts the export as `export-state` pieces.
  it("lets the app assign exportState and posts the export in pieces when the host asks", () => {
    const { page, posted } = load();
    type Yappers = { exportState: unknown };
    const yappers = (page.webxdc as unknown as { yappers: Yappers }).yappers;
    expect(yappers.exportState).toBeNull();
    yappers.exportState = () => ({ board: "x".repeat(5) });
    expect(typeof yappers.exportState).toBe("function");
    const ask = (page as unknown as { __webxdcExportState: (pieceChars: number) => void })
      .__webxdcExportState;
    ask(9);
    const text = JSON.stringify({ board: "xxxxx" });
    expect(text.length).toBe(17);
    expect(posted).toEqual([
      { type: "export-state", seq: 0, last: false, data: text.slice(0, 9) },
      { type: "export-state", seq: 1, last: true, data: text.slice(9) },
    ]);
    posted.length = 0;
    yappers.exportState = "not a function";
    expect(yappers.exportState).toBeNull();
    ask(8);
    expect(posted).toEqual([{ type: "export-state", seq: 0, last: true, data: "", missing: true }]);
    posted.length = 0;
    yappers.exportState = () => {
      throw new Error("broken");
    };
    ask(8);
    expect(posted).toEqual([{ type: "export-state", seq: 0, last: true, data: "", missing: true }]);
  });

  it("rejects importFiles with the host's refusal instead of an empty pick", async () => {
    const { page, posted } = load();
    const picked = page.webxdc.importFiles({ extensions: [".ics"] });
    const request = posted.at(-1) as { id: string };
    (page as unknown as { __webxdcImportFilesResult: (id: string, files: unknown, error: string) => void })
      .__webxdcImportFilesResult(request.id, [], "webxdc_rate_limited");
    await expect(picked).rejects.toThrow("webxdc_rate_limited");
  });

  it("rejects a failed File allocation and clears the stream timer", async () => {
    vi.useFakeTimers();
    try {
      const { page, posted } = load();
      const picked = page.webxdc.importFiles();
      const { id } = posted.at(-1) as { id: string };
      const hooks = page as unknown as {
        __webxdcImportBegin(id: string, files: unknown): void;
        __webxdcImportEnd(id: string, error: null): void;
      };
      hooks.__webxdcImportBegin(id, [{ name: "empty", size: 0 }]);
      vi.stubGlobal("File", class { constructor() { throw new Error("allocation"); } });
      hooks.__webxdcImportEnd(id, null);
      await expect(picked).rejects.toThrow("webxdc_import_failed");
      expect(vi.getTimerCount()).toBe(0);
    } finally { vi.unstubAllGlobals(); vi.useRealTimers(); }
  });

  it("rejects and releases an abandoned stream, ignoring late chunks", async () => {
    vi.useFakeTimers();
    try {
      const { page, posted } = load();
      const picked = page.webxdc.importFiles();
      const { id } = posted.at(-1) as { id: string };
      const hooks = page as unknown as {
        __webxdcImportBegin(id: string, files: unknown): void;
        __webxdcImportChunk(id: string, index: number, data: string): void;
      };
      hooks.__webxdcImportBegin(id, [{ name: "file", size: 2 }]);
      hooks.__webxdcImportChunk(id, 0, btoa("a"));
      vi.advanceTimersByTime(45000);
      await expect(picked).rejects.toThrow("webxdc_import_failed");
      const count = posted.length;
      hooks.__webxdcImportChunk(id, 0, btoa("b"));
      expect(posted).toHaveLength(count);
    } finally { vi.useRealTimers(); }
  });

  it("rejects a phone response with a broken file instead of delivering a partial pick", async () => {
    const { page, posted } = load();
    const picked = page.webxdc.importFiles({ multiple: true });
    const { id } = posted.at(-1) as { id: string };
    page.__webxdcImportFilesResult(id, [{ name: "ok", data: "YQ==" }, { name: "bad" }]);
    await expect(picked).rejects.toThrow("webxdc_import_failed");
  });

  it("assembles a streamed pick from its pieces into one File", async () => {
    const { page, posted } = load();
    const picked = page.webxdc.importFiles({ mimeTypes: ["video/*"] });
    const request = posted.at(-1) as { id: string };
    const hooks = page as unknown as {
      __webxdcImportBegin: (id: string, files: unknown) => void;
      __webxdcImportChunk: (id: string, index: number, data: string) => void;
      __webxdcImportEnd: (id: string, error: string | null) => void;
    };
    hooks.__webxdcImportBegin(request.id, [{ name: "film.mp4", size: 6 }]);
    hooks.__webxdcImportChunk(request.id, 0, btoa("abc"));
    expect(posted.at(-1)).toEqual({ type: "import-ack", id: request.id, index: 0, received: 3 });
    hooks.__webxdcImportChunk(request.id, 0, btoa("def"));
    expect(posted.at(-1)).toEqual({ type: "import-ack", id: request.id, index: 0, received: 6 });
    hooks.__webxdcImportEnd(request.id, null);
    const files = (await picked) as File[];
    expect(files).toHaveLength(1);
    expect(files[0]!.name).toBe("film.mp4");
    expect(await files[0]!.text()).toBe("abcdef");
  });

  it("refuses a streamed pick that arrives short or long", async () => {
    const { page, posted } = load();
    const hooks = page as unknown as {
      __webxdcImportBegin: (id: string, files: unknown) => void;
      __webxdcImportChunk: (id: string, index: number, data: string) => void;
      __webxdcImportEnd: (id: string, error: string | null) => void;
    };
    const short = page.webxdc.importFiles();
    const first = (posted.at(-1) as { id: string }).id;
    hooks.__webxdcImportBegin(first, [{ name: "a.bin", size: 6 }]);
    hooks.__webxdcImportChunk(first, 0, btoa("abc"));
    hooks.__webxdcImportEnd(first, null);
    await expect(short).rejects.toThrow("webxdc_import_failed");

    const long = page.webxdc.importFiles();
    const second = (posted.at(-1) as { id: string }).id;
    hooks.__webxdcImportBegin(second, [{ name: "b.bin", size: 2 }]);
    hooks.__webxdcImportChunk(second, 0, btoa("abc"));
    await expect(long).rejects.toThrow("webxdc_import_failed");
  });
});
