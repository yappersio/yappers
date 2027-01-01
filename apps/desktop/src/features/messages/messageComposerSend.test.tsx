// What a DM's Send takes when its files have to be looked at first: exactly the selection that was
// looked at. The real composer and tray run over a scripted look at the files and a scripted send.

import { act } from "react";
import type { Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { SpaceAttachmentSelection } from "../../bridge/backend";
import { attachmentSelectionUnstrippable } from "../../bridge/attachmentImagePreviewsBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { confirmQueue } from "../../shared/ui/overlay/useConfirm";
import { installMiniDom } from "../../test/miniDom";
import { conversationDrafts } from "../composer/conversationDrafts";
import { chatLockStore } from "../chatLock/chatLockStore";
import { sendDirectFiles } from "./directSendQueue";
import { dmDraftKey } from "./dmDrafts";
import { dmTray, dmTrayKey } from "./dmTrayStore";
import { MessageComposer } from "./MessageComposer";

const composer = vi.hoisted(() => ({
  submit: null as (() => void) | null,
  pickedFiles: null as ((files: File[]) => Promise<void>) | null,
}));
vi.mock("../composer/ChatComposer", () => ({
  ChatComposer: (props: { onSubmit(): void; onPickedFiles(files: File[]): Promise<void> }) => {
    composer.submit = props.onSubmit;
    composer.pickedFiles = props.onPickedFiles;
    return null;
  },
}));
vi.mock("../../bridge/attachmentImagePreviewsBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/attachmentImagePreviewsBridge")>()), attachmentSelectionUnstrippable: vi.fn(),
}));
vi.mock("./directSendQueue", async (original) => ({
  ...(await original<typeof import("./directSendQueue")>()), sendDirectFiles: vi.fn(async () => undefined),
}));
vi.mock("./DmTypingLine", () => ({ DmTypingLine: () => null }));
vi.mock("./useDmTypingSender", () => ({ useDmTypingSender: () => ({ input() {}, stop() {} }) }));
vi.mock("./useDmPoke", () => ({ useDmPoke: () => ({ gate: null, cooldownMs: 0, send: vi.fn() }) }));
// The list of names to mention floats over a laid-out page, which this one is not.
vi.mock("../composer/useMentionSuggest", () => ({
  useMentionSuggest: () => ({ follow() {}, onKeyDown() {}, onSelect() {}, inputAria: {}, list: null }),
}));
vi.mock("../composer/useFileDrop", () => ({ useFileDrop: () => ({ over: false, rect: null, count: 0 }) }));

const TARGET = { accountId: "a".repeat(64), peerAccountId: "b".repeat(64) };
const KEY = dmTrayKey(TARGET), DRAFT = dmDraftKey(KEY);
const files = (generation: number, ...names: string[]): SpaceAttachmentSelection => ({
  selectionToken: "token", generation, expiresAtMs: "9999999999999", files: names.map((fileName) => ({ fileName, sizeBytes: "9" })),
});

let root: Root;
/** The looks at the files the composer asked for, answered by hand with the files that keep their details. */
let looks: ((unstrippable: number[]) => Promise<void>)[];

beforeEach(async () => {
  const document = installMiniDom();
  const { createRoot } = await import("react-dom/client");
  const container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container as unknown as Element);
  looks = [];
  vi.mocked(attachmentSelectionUnstrippable).mockImplementation(() => new Promise((resolve) => {
    looks.push((indexes) => act(async () => resolve(indexes)));
  }));
  vi.mocked(sendDirectFiles).mockClear();
  dmTray.store.setState({ trays: { [KEY]: { selection: files(0, "report.pdf"), work: null, errorCode: null } } });
  conversationDrafts.setFree(DRAFT, "here it is");
  await act(async () => root.render(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <MessageComposer {...TARGET} peerName="Aiko" />
    </I18nProvider>,
  ));
});
afterEach(async () => {
  await act(async () => root.unmount());
  confirmQueue.drain();
  dmTray.store.setState({ trays: {} });
  conversationDrafts.forget(DRAFT);
  chatLockStore.setState({ status: null, session: null });
  vi.unstubAllGlobals();
});
const send = () => act(async () => composer.submit!());
const add = () => act(async () => { await dmTray.adopt(TARGET, async () => files(1, "report.pdf", "diary.heic")); });
const answer = (confirmed: boolean) => act(async () => {
  confirmQueue.settle(confirmQueue.head()!.id, { status: confirmed ? "confirmed" : "cancelled" });
});

it("sends the files it looked at, with their caption", async () => {
  await send();
  await looks[0]!([]);
  expect(vi.mocked(sendDirectFiles).mock.calls[0]?.[0].files?.files.map((file) => file.fileName)).toEqual(["report.pdf"]);
  expect(conversationDrafts.read(DRAFT).text).toBe("");
  expect(dmTray.store.getState().trays[KEY]).toBeUndefined();
});

it("sends nothing when a file joined during the look, and looks at all of them on the next Send", async () => {
  await send();
  await add();
  await looks[0]!([]);
  expect(sendDirectFiles).not.toHaveBeenCalled();
  expect(conversationDrafts.read(DRAFT).text).toBe("here it is");
  expect(dmTray.store.getState().trays[KEY]?.selection?.files).toHaveLength(2);

  await send();
  await looks[1]!([1]);
  expect(confirmQueue.head()?.request.description).toContain("diary.heic");
  await answer(true);
  const sent = vi.mocked(sendDirectFiles).mock.calls[0]![0].files!;
  expect(sent.files.map((file) => file.fileName)).toEqual(["report.pdf", "diary.heic"]);
  expect(sent.selection).toEqual({ selectionToken: "token", generation: 1, allowUnstripped: true });
});

it("does not stretch an agreement over a file that joined while the question was open", async () => {
  await send();
  await looks[0]!([0]);
  await add();
  await answer(true);
  expect(sendDirectFiles).not.toHaveBeenCalled();
  expect(conversationDrafts.read(DRAFT).text).toBe("here it is");
  expect(dmTray.store.getState().trays[KEY]?.selection?.generation).toBe(1);
});

it("takes no files into the tray of a chat that locked", async () => {
  dmTray.store.setState({ trays: {} });
  chatLockStore.getState().applyStatus({ canLock: true, deviceAuth: false, appPassword: true, entryVisible: true,
    entryUnread: 0, codeSet: false, locked: [`dm:${TARGET.peerAccountId}`], sessionOpen: false, seq: 1 });
  await act(async () => composer.pickedFiles!([new File(["text"], "late.txt")]));
  expect(dmTray.store.getState().trays[KEY]).toBeUndefined();
});
