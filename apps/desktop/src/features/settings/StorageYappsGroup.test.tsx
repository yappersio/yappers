import type { ComponentProps } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { StorageYapp, YappCleanupSummary } from "../../bridge/storageBridge";
import { webxdcIcon } from "../../bridge/webxdcBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { loadCatalog } from "../../i18n/catalogs/loadCatalog";
import { supportedLocales, type Locale } from "../../i18n/locale";
import type { ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { byRole, parseMarkup, textContent } from "../../test/markup";
import { webxdcStore, type WebxdcRunner } from "../webxdc/webxdcStore";
import { loadYappIcon, resetYappIcons } from "../webxdc/yappIcon";

import { StorageYappsGroup, sortStorageYapps, yappRowBytes } from "./StorageYappsGroup";

const seen = vi.hoisted(() => ({
  answer: "confirmed" as "confirmed" | "cancelled",
  requests: [] as ConfirmRequest[],
  clicks: new Map<string, () => void>(),
  deletes: [] as unknown[],
  result: { cleared: 1, failed: 0, freedBytes: 2_048 },
  toasts: [] as string[],
}));

vi.mock("../../bridge/webxdcBridge", () => ({ webxdcIcon: vi.fn() }));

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
    return Promise.resolve(seen.result);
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
  locale: Locale = "en",
  onChanged = async () => { changed += 1; },
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <StorageYappsGroup yapps={rows} cleanup={cleanup} epoch={1} isCurrent={() => true}
        onChanged={onChanged} />
    </I18nProvider>,
  );
}

async function settle(): Promise<void> {
  for (let turn = 0; turn < 5; turn += 1) await Promise.resolve();
}

beforeEach(() => {
  resetYappIcons();
  vi.mocked(webxdcIcon).mockReset();
  seen.answer = "confirmed";
  seen.requests = [];
  seen.clicks.clear();
  seen.deletes = [];
  seen.result = { cleared: 1, failed: 0, freedBytes: 2_048 };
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

  it("removes only the affected bubble after the host closes it to delete storage", async () => {
    const sessions = ROWS.map((row) => ({ instance: { instance: row.instance } }) as WebxdcRunner);
    webxdcStore.setState({ minimized: sessions });
    try {
      draw();
      seen.clicks.get("Delete data of Checklist")!();
      await settle();
      expect(webxdcStore.getState().minimized).toEqual(sessions.filter((item) => item.instance.instance !== "1".repeat(32)));
    } finally {
      webxdcStore.setState({ minimized: [] });
    }
  });

  it("tells a host and a DM that their shared state stays", async () => {
    draw();
    seen.answer = "cancelled";
    seen.clicks.get("Delete data of Boncuk")!();
    await settle();
    seen.clicks.get("Delete data of Poll")!();
    await settle();
    expect(seen.requests[0]!.description).toContain("You host this Yapp, so its shared state stays here");
    expect(seen.requests[0]!.description).toContain("97.7 KB");
    expect(seen.requests[1]!.description).toContain("In this chat its shared state stays here");
    expect(seen.deletes).toEqual([]);
    expect(changed).toBe(0);
  });

  it("confirms the total removable bytes and sends only the listed instances", async () => {
    draw();
    seen.clicks.get("Delete all Yapp data")!();
    await settle();
    expect(seen.requests).toHaveLength(1);
    expect(seen.requests[0]!.description).toContain("3 Yapps");
    expect(seen.requests[0]!.description).toContain("99.2 KB");
    expect(seen.deletes).toEqual([{ instances: [ROWS[2]!.instance, ROWS[0]!.instance, ROWS[1]!.instance] }]);
  });

  it("drops cleared data on refresh even if the message and its bundle remain", async () => {
    let html = draw([yapp({})], CLEANUP, "en", async () => {
      expect(seen.deletes).toEqual([{ instances: ["1".repeat(32)] }]);
      html = draw([yapp({ bytes: 0, stateBytes: 0, webStorageBytes: 0 })]);
    });
    seen.clicks.get("Delete data of Checklist")!();
    await settle();
    expect(textContent(parseMarkup(html))).toContain("No Yapp keeps data on this device.");
    expect(html).not.toContain("Checklist");
    expect(byRole(html, "button", "Delete all Yapp data")).toBeNull();
  });

  it("refreshes a stale selection without reporting a successful 0 B deletion", async () => {
    seen.result = { cleared: 0, failed: 0, freedBytes: 0 };
    draw();
    seen.clicks.get("Delete data of Checklist")!();
    await settle();
    expect(changed).toBe(1);
    expect(seen.toasts).toEqual(["The storage list changed. Review it and try again."]);
  });

  it("keeps distinct Checklists and counts only the unique removable instances", async () => {
    const first = yapp({});
    const other = yapp({ instance: "4".repeat(32), hosted: true, webStorageBytes: 0, stateBytes: 1024 });
    const html = draw([first, other, first]);
    expect(html.match(/data-instance=/gu)).toHaveLength(2);
    seen.clicks.get("Delete all Yapp data")!();
    await settle();
    expect(seen.deletes).toEqual([{ instances: [first.instance] }]);
    expect(seen.requests[0]!.description).toContain("1 Yapp,");
  });

  it("explains protected state in place of both trash controls", () => {
    const kept = { webStorageBytes: 0, stateBytes: 1024 };
    const html = draw([
      yapp({ ...kept, hosted: true }),
      yapp({ ...kept, instance: "2".repeat(32), context: "dm" }),
      yapp({ ...kept, instance: "3".repeat(32), context: "room", hosted: true }),
    ]);
    const text = textContent(parseMarkup(html));
    expect(text).toContain("delete the Yapp message");
    expect(text).toContain("message history");
    expect(text).toContain("replace the app");
    expect(html).toContain('class="storage-yapp-host"');
    expect(seen.clicks.size).toBe(0);
  });

  it("shows the action for each kind of protected state in all six languages", async () => {
    const contexts = ["dm", "channel", "room"] as const;
    const rows = contexts.map((context, index) => yapp({
      context, instance: String(index + 1).repeat(32), hosted: context === "channel",
      webStorageBytes: 0, stateBytes: 1024,
    }));
    for (const locale of supportedLocales) {
      const { settings, webxdc } = await loadCatalog(locale);
      const text = textContent(parseMarkup(draw(rows, CLEANUP, locale)));
      expect(text).toContain(webxdc.infoTitle);
      expect(text).toContain(webxdc.infoRemove);
      for (const context of contexts) {
        expect(text).toContain(settings.storageYappKept[context]);
      }
      expect(text).not.toContain(settings.storageYappDeleteAll);
    }
  });

  it("renders the instance's own icon in the storage row", async () => {
    const row = yapp({ iconHash: "a".repeat(64) });
    vi.mocked(webxdcIcon).mockResolvedValue({ mime: "image/png", base64: "AAAA" });
    await loadYappIcon({ kind: "instance", instance: row.instance, iconHash: row.iconHash });
    expect(draw([row])).toContain('src="data:image/png;base64,AAAA"');
  });
});

describe("Yapp row sizes", () => {
  it("count the bundle share with the data and sort largest first", () => {
    expect(yappRowBytes(ROWS[0]!)).toBe(1_024 + 4_096);
    expect(sortStorageYapps(ROWS, "en").map((row) => row.name)).toEqual(["Boncuk", "Checklist", "Poll"]);
  });
});
