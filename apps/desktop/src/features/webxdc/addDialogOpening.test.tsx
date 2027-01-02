// Add app prepares a Yapp for one opening only: closed, or opened for another chat, nothing of it is
// sent and nothing of it reaches the new dialog; and a file dropped while it works is not taken.

import { act } from "react";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { myYappsAddFile, myYappsBundle } from "../../bridge/myYappsBridge";
import { webxdcSendInstance } from "../../bridge/webxdcBridge";
import { webxdcBundleSetup, type YappSetupField } from "../../bridge/yappSetupBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { installMiniDom, type MiniElement } from "../../test/miniDom";
import { closeWebxdcAdd, openWebxdcAdd, webxdcStore } from "./webxdcStore";
import { WebxdcAddDialog } from "./WebxdcAddDialog";

vi.mock("../../shared/ui/overlay/HubDialog", () => ({
  HubDialog: ({ title, children, footer }: { title: string; children: React.ReactNode; footer?: React.ReactNode }) =>
    <section><h2>{title}</h2>{children}{footer}</section>,
}));
vi.mock("../../shared/ui/primitive/HubTabs", () => ({
  HubTabs: ({ value, items, onValueChange }: { value: string; items: { id: string; content: React.ReactNode }[]; onValueChange(id: string): void }) =>
    <nav><button type="button" aria-label="to add" onClick={() => onValueChange("add")} />{items.find((item) => item.id === value)?.content}</nav>,
}));
vi.mock("./MyYappsMenu", () => ({ MyYappsList: () => null }));
vi.mock("./YappSetupForm", () => ({ YappSetupForm: () => <i>setup form</i> }));
vi.mock("./WebxdcCard", () => ({ WebxdcAppIcon: () => null }));
vi.mock("./saveToMyYapps", () => ({ refreshSavedYapps: vi.fn(async () => undefined) }));
vi.mock("../../bridge/yappSetupBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/yappSetupBridge")>()), webxdcBundleSetup: vi.fn(),
}));
vi.mock("../../bridge/myYappsBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/myYappsBridge")>()), myYappsBundle: vi.fn(), myYappsAddFile: vi.fn(),
  myYappsList: vi.fn(async () => ({ official: [{ id: "e".repeat(64), name: "Chess", description: null, fileName: "chess.xdc", size: 4 }], yapps: [] })),
}));
vi.mock("../../bridge/webxdcBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/webxdcBridge")>()),
  webxdcSendInstance: vi.fn(async () => "1".repeat(32)), webxdcInstances: vi.fn(async () => []),
}));

const AIKO = { kind: "dm", peerAccountId: "b".repeat(64), name: "Aiko" } as const;
const KEN = { kind: "dm", peerAccountId: "c".repeat(64), name: "Ken" } as const;
const FIELD = { id: "size", label: "Size" } as unknown as YappSetupField;

function deferred<T>() {
  let resolve!: (value: T) => void;
  return { promise: new Promise<T>((done) => { resolve = done; }), resolve: (value: T) => act(async () => resolve(value)) };
}
let container: MiniElement;
let root: Root;
const button = (label: string) => container.elements().find((element) => element.tagName === "BUTTON" && element.getAttribute("aria-label") === label)!;
const pick = () => act(async () => container.elements().find((element) => element.tagName === "BUTTON" && element.textContent.includes("Chess"))!.click());
const open = (chat: typeof AIKO | typeof KEN) => act(async () => openWebxdcAdd(chat));

beforeEach(async () => {
  const document = installMiniDom();
  const { createRoot } = await import("react-dom/client");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container as unknown as Element);
  vi.mocked(webxdcSendInstance).mockClear();
  vi.mocked(myYappsAddFile).mockReset();
  vi.mocked(myYappsBundle).mockReset().mockResolvedValue(Uint8Array.of(1));
  vi.mocked(webxdcBundleSetup).mockReset().mockResolvedValue([]);
  webxdcStore.setState({ ...webxdcStore.getInitialState(), accountId: "a".repeat(64) }, true);
  await act(async () => root.render(<I18nProvider initialPreference="en" systemLanguages={["en"]}><WebxdcAddDialog /></I18nProvider>));
  await open(AIKO);
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

it("sends the Yapp picked in the opening that is still there", async () => {
  await pick();
  expect(webxdcSendInstance).toHaveBeenCalledTimes(1);
  expect(webxdcStore.getState().addTo).toBeNull();
});

it.each(["bundle", "setup"] as const)("sends nothing when it was closed while its %s was read", async (step) => {
  const bundle = deferred<Uint8Array>(), setup = deferred<YappSetupField[]>();
  if (step === "bundle") vi.mocked(myYappsBundle).mockReturnValue(bundle.promise);
  else vi.mocked(webxdcBundleSetup).mockReturnValue(setup.promise);
  await pick();
  await act(async () => closeWebxdcAdd());
  await (step === "bundle" ? bundle.resolve(Uint8Array.of(1)) : setup.resolve([]));
  expect(webxdcSendInstance).not.toHaveBeenCalled();
});

it.each([["no setup", []], ["a setup form", [FIELD]]])("leaves the dialog of another chat alone: %s", async (_name, fields) => {
  const setup = deferred<YappSetupField[]>();
  vi.mocked(webxdcBundleSetup).mockReturnValue(setup.promise);
  await pick();
  // In one turn, as a shortcut that closes one and opens the next would.
  await act(async () => { closeWebxdcAdd(); openWebxdcAdd(KEN); });
  await setup.resolve(fields);
  expect(webxdcSendInstance).not.toHaveBeenCalled();
  expect(webxdcStore.getState().addTo).toBe(KEN);
  expect(container.textContent).not.toContain("setup form");
});

it("takes no dropped or chosen file while it is busy", async () => {
  const file = { name: "board.xdc", size: 4, arrayBuffer: async () => new ArrayBuffer(4) };
  const setup = deferred<YappSetupField[]>();
  vi.mocked(webxdcBundleSetup).mockReturnValue(setup.promise);
  await pick();
  await act(async () => button("to add").click());
  const zone = container.elements().find((element) => element.getAttribute("data-part") === "drop")!;
  const input = container.elements().find((element) => element.tagName === "INPUT")!;
  const send = (target: MiniElement, type: string, more: object) => act(async () => {
    const path = [target];
    while (path.at(-1)!.parentNode !== null) path.push(path.at(-1)!.parentNode!);
    const event = { type, target, bubbles: true, cancelable: true, timeStamp: 0, preventDefault() {}, stopPropagation() {}, ...more };
    for (const node of [...path].reverse()) node.hear(event, true);
    for (const node of path) node.hear(event, false);
  });
  Object.assign(input, { files: [file], value: "board.xdc", type: "file" });
  await send(zone, "drop", { dataTransfer: { files: [file] } });
  await send(input, "change", {});
  expect(myYappsAddFile).not.toHaveBeenCalled();
  await setup.resolve([]);
});
