import type { ComponentProps } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { StorageYapp, YappCleanupSummary } from "../../bridge/storageBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import type { ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { byRole, parseMarkup, textContent } from "../../test/markup";

import { StorageYappsGroup, sortStorageYapps, yappRowBytes } from "./StorageYappsGroup";

const seen = vi.hoisted(() => ({
  answer: "confirmed" as "confirmed" | "cancelled",
  requests: [] as ConfirmRequest[],
  clicks: new Map<string, () => void>(),
  deletes: [] as unknown[],
  toasts: [] as string[],
}));

vi.mock("../../shared/ui/overlay/useConfirm", () => ({
  useConfirm: () => (request: ConfirmRequest) => {
    seen.requests.push(request);
    return Promise.resolve({ status: seen.answer });
  },
}));

vi.mock("../../shared/ui/overlay/toast", () => ({
  toast: { show: ({ title }: { title: string }) => seen.toasts.push(title) },
}));

vi.mock("../../bridge/storageBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/storageBridge")>()),
  storageYappDelete: (target: unknown) => {
    seen.deletes.push(target);
    return Promise.resolve({ cleared: 1, failed: 0, freedBytes: 2_048 });
  },
}));

vi.mock("../../shared/ui/primitive/HubButton", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../shared/ui/primitive/HubButton")>();
  return {
    ...original,
    HubButton: (props: ComponentProps<typeof original.HubButton>) => {
      seen.clicks.set(String(props.children), () => props.onClick?.({} as never));
      return <original.HubButton {...props} />;
    },
    HubIconButton: (props: ComponentProps<typeof original.HubIconButton>) => {
      seen.clicks.set(props.label, () => props.onClick?.({} as never));
      return <original.HubIconButton {...props} />;
    },
  };
});

const DAY = 86_400_000;
const NOW = 1_800_000_000_000;

function yapp(overrides: Partial<StorageYapp>): StorageYapp {
  return {
    instance: "1".repeat(32),
    name: "Checklist",
    iconHash: null,
    context: "channel",
    scopeKey: "space:a",
    chat: "Tokyo Crew · #general",
    bytes: 1_024,
    stateBytes: 768,
    webStorageBytes: 256,
    bundleBytes: 4_096,
    createdAtMs: NOW - 40 * DAY,
    lastOpenedAtMs: NOW - DAY,
    hosted: false,
    ...overrides,
  };
}

const ROWS: StorageYapp[] = [
  yapp({}),
  yapp({ instance: "2".repeat(32), name: "Poll", context: "dm", chat: "Aiko", bytes: 512, stateBytes: 0,
    webStorageBytes: 512, bundleBytes: 100, lastOpenedAtMs: null }),
  yapp({ instance: "3".repeat(32), name: "Boncuk", bytes: 900_000, stateBytes: 800_000, webStorageBytes: 100_000,
    hosted: true }),
];

const CLEANUP: YappCleanupSummary = { lastPassAtMs: NOW - 3_600_000, freedBytes: 3_145_728, cleaned: 2 };

let changed = 0;

function draw(
  rows: StorageYapp[] = ROWS,
  cleanup: YappCleanupSummary = CLEANUP,
  locale: "en" | "tr" = "en",
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <StorageYappsGroup yapps={rows} cleanup={cleanup} epoch={1} isCurrent={() => true}
        onChanged={() => { changed += 1; return Promise.resolve(); }} />
    </I18nProvider>,
  );
}

async function settle(): Promise<void> {
  for (let turn = 0; turn < 5; turn += 1) await Promise.resolve();
}

beforeEach(() => {
  seen.answer = "confirmed";
  seen.requests = [];
  seen.clicks.clear();
  seen.deletes = [];
  seen.toasts = [];
  changed = 0;
});

describe("the Yapps storage group", () => {
  it("lists each Yapp with where it lives, when it was opened and about how much it takes, largest first", () => {
    const text = textContent(parseMarkup(draw()));
    const order = ["Boncuk", "Checklist", "Poll"].map((name) => text.indexOf(name));
    expect(order).toEqual([...order].sort((left, right) => left - right));
    expect(text).toContain("Tokyo Crew · #general");
    expect(text).toContain("Direct message with Aiko");
    expect(text).toContain("Last opened");
    expect(text).toContain("Not opened on this device");
    expect(text).toContain("About 5 KB");
    expect(text).toContain("shared state 768 B, local storage 256 B, app 4 KB");
    expect(text).toContain("You host it");
    expect(text).toContain("Delete all Yapp data");
    expect(text).toContain("Freed 3 MB from 2 Yapps since the app started");
  });

  it("says when nothing is kept, and when the first check has not run", () => {
    const text = textContent(parseMarkup(draw([], { lastPassAtMs: null, freedBytes: 0, cleaned: 0 })));
    expect(text).toContain("No Yapp keeps data on this device.");
    expect(text).toContain("The first check runs shortly after the app starts.");
    expect(text).not.toContain("Delete all Yapp data");
  });

  it("is in Turkish too", () => {
    const text = textContent(parseMarkup(draw(ROWS, CLEANUP, "tr")));
    expect(text).toContain("Tüm Yapp verilerini sil");
    expect(text).toContain("Özel mesaj: Aiko");
    expect(text).toContain("Otomatik temizlik");
  });

  it("asks before deleting one Yapp's data, says the message and others' copies stay, then deletes only it", async () => {
    draw();
    seen.clicks.get("Delete data of Checklist")!();
    await settle();
    expect(seen.requests).toHaveLength(1);
    const request = seen.requests[0]!;
    expect(request.tone).toBe("danger");
    expect(request.description).toContain("The message stays in the chat and other members keep their copies");
    expect(request.description).toContain("its shared state comes back from them");
    expect(seen.deletes).toEqual([{ instances: ["1".repeat(32)] }]);
    expect(seen.toasts).toEqual(["Yapp data deleted, 2 KB freed."]);
    expect(changed).toBe(1);
  });

  it("tells a host and a DM that their shared state stays", async () => {
    draw();
    seen.answer = "cancelled";
    seen.clicks.get("Delete data of Boncuk")!();
    await settle();
    seen.clicks.get("Delete data of Poll")!();
    await settle();
    expect(seen.requests[0]!.description).toContain("You host this Yapp, so its shared state stays here");
    expect(seen.requests[1]!.description).toContain("In this chat its shared state stays here");
    expect(seen.deletes).toEqual([]);
    expect(changed).toBe(0);
  });

  it("deletes every Yapp's data only after one confirmation that counts them", async () => {
    draw();
    seen.clicks.get("Delete all Yapp data")!();
    await settle();
    expect(seen.requests).toHaveLength(1);
    expect(seen.requests[0]!.description).toContain("3 Yapps");
    expect(seen.requests[0]!.description).toContain("local storage only this device kept is gone for good");
    expect(seen.deletes).toEqual([{ all: true }]);
  });

  it("never offers to delete a row with nothing to free", () => {
    const html = draw([yapp({ bytes: 0, stateBytes: 0, webStorageBytes: 0 })]);
    const button = byRole(html, "button", "Delete data of Checklist");
    expect(button).not.toBeNull();
    expect(button!.attrs["aria-disabled"]).toBe("true");
  });
});

describe("Yapp row sizes", () => {
  it("count the bundle share with the data and sort largest first", () => {
    expect(yappRowBytes(ROWS[0]!)).toBe(1_024 + 4_096);
    expect(sortStorageYapps(ROWS, "en").map((row) => row.name)).toEqual(["Boncuk", "Checklist", "Poll"]);
  });
});
