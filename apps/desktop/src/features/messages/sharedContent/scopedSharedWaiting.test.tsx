// A download the host queued: the panel says it waits, offers neither Open nor Save, and follows the
// channel until the file is here or its wait has ended.

import { act, useEffect } from "react";
import type { Root } from "react-dom/client";
import { useStore } from "zustand";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { scopedSharedContent } from "../../../bridge/dmAttachmentsBridge";
import type { AppInvalidatedEvent } from "../../../bridge/stateEvents";
import { I18nProvider } from "../../../i18n/I18nProvider";
import { installMiniDom } from "../../../test/miniDom";
import { downloadScopedAttachment } from "../../scopedSpaces/scopedAttachmentReceiveActions";
import { ScopedSharedContent } from "./ScopedSharedContent";
import type { SharedContent } from "./sharedContentController";
import type { ScopedSharedRow } from "./sharedRows";

const world = vi.hoisted(() => ({
  item: null as null | { state: string; stateLabel: string; save: unknown; onPrimary(): void },
  changed: null as null | ((event: AppInvalidatedEvent) => void), stops: 0,
}));
vi.mock("./SharedItems", () => ({ SharedFileItem: (props: NonNullable<typeof world.item>) => { world.item = props; return null; }, SharedLinkItem: () => null }));
vi.mock("./SharedContentPanel", () => ({
  SharedContentPanel: ({ content, renderRow }: { content: SharedContent<ScopedSharedRow>; renderRow(row: ScopedSharedRow, layout: "row"): React.ReactNode }) => {
    const rows = useStore(content.store, (state) => state.kinds.files.rows);
    useEffect(() => content.select("files"), [content]);
    return <div>{rows.map((row) => <div key={row.key}>{renderRow(row, "row")}</div>)}</div>;
  },
}));
vi.mock("../../../bridge/stateEvents", async (original) => ({
  ...(await original<typeof import("../../../bridge/stateEvents")>()),
  listenForInvalidations: vi.fn(async (handler: NonNullable<typeof world.changed>) => { world.changed = handler; return () => { world.stops += 1; }; }),
}));
vi.mock("../../../bridge/dmAttachmentsBridge", async (original) => ({
  ...(await original<typeof import("../../../bridge/dmAttachmentsBridge")>()), scopedSharedContent: vi.fn(),
}));
vi.mock("../../scopedSpaces/scopedAttachmentReceiveActions", () => ({ downloadScopedAttachment: vi.fn(), saveScopedAttachment: vi.fn() }));
vi.mock("../../../shared/ui/viewer/useAttachmentSafety", () => ({
  useAttachmentSafety: () => null, useAttachmentActionTarget: (_account: string, key: string) => ({ key, isCurrent: () => true }),
}));

const ACCOUNT = "a".repeat(64), SPACE = "b".repeat(64), CHANNEL = "c".repeat(64);
const NAMING = { localAccountId: ACCOUNT, localName: null, youLabel: "You", contacts: [], memberNames: new Map() };
const host = (state: string) => vi.mocked(scopedSharedContent).mockImplementation(async () => ({ nextCursor: null, entries: [{
  createOperationId: "d".repeat(64), authorAccountId: "e".repeat(64), authorDisplayName: null, originAccountId: null, createdAtMs: 1,
  item: { kind: "attachment", attachment: { originOperationId: "f".repeat(64), fileName: "plan.pdf", mediaType: "application/pdf",
    ciphertextBytes: 100, plaintextBytes: 90, state } } }] }) as never);
const change = () => act(async () => world.changed!({ revision: 1, accountId: ACCOUNT, sessionId: 1, full: false, fullCause: null,
  scopes: [{ kind: "spaceChannel", spaceId: SPACE, channelId: CHANNEL }] }));
let root: Root;

beforeEach(async () => {
  const document = installMiniDom();
  const { createRoot } = await import("react-dom/client");
  root = createRoot(document.createElement("div") as unknown as Element);
  Object.assign(world, { item: null, changed: null, stops: 0 });
  host("not_downloaded");
  await act(async () => root.render(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedSharedContent spaceId={SPACE} channelId={CHANNEL} channelName="general" naming={NAMING} signal={null} onShow={async () => "loaded"} />
    </I18nProvider>,
  ));
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

it.each([["available", "available"], ["not_downloaded", "downloadable"]])("waits, then follows the channel to %s", async (next, shown) => {
  expect(world.item!.state).toBe("downloadable");
  let queued!: (result: { ok: true; waiting: boolean }) => void;
  vi.mocked(downloadScopedAttachment).mockReturnValue(new Promise((resolve) => { queued = resolve; }));
  await act(async () => world.item!.onPrimary());
  expect(world.item!.state).toBe("downloading");
  host("waiting");
  await act(async () => queued({ ok: true, waiting: true }));
  expect(world.item).toMatchObject({ state: "waiting", stateLabel: "Waiting…", save: null });
  host(next);
  await change();
  expect(world.item!.state).toBe(shown);
  expect(world.stops).toBe(1);
});
