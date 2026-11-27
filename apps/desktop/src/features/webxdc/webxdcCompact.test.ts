import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { webxdcCompactRoom } from "../../bridge/webxdcBridge";
import { presentCommandError } from "../../i18n/commandErrors";
import { webxdcMessages as de } from "../../i18n/catalogs/de/webxdc";
import { webxdcMessages as en } from "../../i18n/catalogs/en/webxdc";
import { webxdcMessages as es } from "../../i18n/catalogs/es/webxdc";
import { webxdcMessages as fr } from "../../i18n/catalogs/fr/webxdc";
import { webxdcMessages as ptBR } from "../../i18n/catalogs/pt-BR/webxdc";
import { webxdcMessages as tr } from "../../i18n/catalogs/tr/webxdc";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const INSTANCE = "a".repeat(32);

describe("Yapp compaction", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("asks the host to compact the open app room Yapp and returns the new pin", async () => {
    vi.mocked(invoke).mockResolvedValue("pin-id");
    await expect(webxdcCompactRoom(INSTANCE)).resolves.toBe("pin-id");
    expect(invoke).toHaveBeenCalledWith("webxdc_compact_room", { instance: INSTANCE });
  });

  it("refuses an instance handle that is not hex before calling the host", async () => {
    await expect(webxdcCompactRoom("not hex")).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("says what is lost in every language", () => {
    expect(en.compactText).toContain("not kept");
    for (const catalog of [en, tr, de, es, fr, ptBR]) {
      for (const key of ["compactAction", "compactTitle", "compactText", "compactConfirm", "toastCompacted"] as const) {
        expect(catalog[key].length).toBeGreaterThan(0);
      }
    }
    expect(new Set([en, tr, de, es, fr, ptBR].map((catalog) => catalog.compactText)).size).toBe(6);
  });

  it("explains each refusal in every language", () => {
    for (const code of ["webxdc_compact_unsupported", "webxdc_compact_too_large", "webxdc_compact_unavailable", "webxdc_waiting_for_state"]) {
      for (const locale of ["en", "tr", "de", "es", "fr", "pt-BR"] as const) {
        expect(presentCommandError(locale, code).message.length).toBeGreaterThan(0);
      }
      expect(presentCommandError("en", code).message).not.toBe(presentCommandError("tr", code).message);
    }
  });
});
