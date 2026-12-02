import { describe, expect, it, vi } from "vitest";

import {
  FILE_DROP_GRANTED_EVENT,
  newDropId,
  webviewFileDropHost,
  windowsFileDropTransport,
  type FileDropListen,
} from "./windowsFileDrop";

const file = { name: "film.mp4", type: "video/mp4", size: 1 } as File;

describe("the WebView2 file-drop handoff", () => {
  it("is there only where postMessageWithAdditionalObjects exists", () => {
    const host = { chrome: { webview: { postMessageWithAdditionalObjects: () => undefined } } };
    expect(webviewFileDropHost(host)).not.toBeNull();
    expect(webviewFileDropHost({ chrome: { webview: {} } })).toBeNull();
    expect(webviewFileDropHost({})).toBeNull();
  });

  it("makes a 32-hex drop id", () => {
    expect(newDropId()).toMatch(/^[0-9a-f]{32}$/u);
    expect(newDropId()).not.toBe(newDropId());
  });

  it("posts the files and answers with the id the host grants", async () => {
    let grant: (event: { payload: { id?: unknown } }) => void = () => undefined;
    const stop = vi.fn();
    const listen = vi.fn(async (event: string, handler: (event: { payload: { id?: unknown } }) => void) => {
      expect(event).toBe(FILE_DROP_GRANTED_EVENT);
      grant = handler;
      return stop;
    });
    const posted: unknown[] = [];
    const host = {
      chrome: {
        webview: {
          postMessageWithAdditionalObjects: (message: unknown) => {
            posted.push(message);
            grant({ payload: { id: (message as { id: string }).id } });
          },
        },
      },
    };
    const transport = windowsFileDropTransport(host, listen as unknown as FileDropListen);
    const id = await transport!.begin([file]);
    expect(id).toMatch(/^[0-9a-f]{32}$/u);
    expect(posted).toEqual([{ kind: "yappers-file-drop", id }]);
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("gives up when the post throws, without a grant", async () => {
    const stop = vi.fn();
    const listen = vi.fn(async () => stop);
    const host = {
      chrome: {
        webview: {
          postMessageWithAdditionalObjects: () => {
            throw new Error("no objects");
          },
        },
      },
    };
    expect(await windowsFileDropTransport(host, listen as unknown as FileDropListen)!.begin([file])).toBeNull();
    expect(stop).toHaveBeenCalledTimes(1);
  });
});
