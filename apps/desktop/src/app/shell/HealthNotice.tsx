import { useEffect } from "react";

import { getAppHealth, type HealthAttention } from "../../bridge/appHealthBridge";
import { diagnosticsReport, readDiagnostics } from "../../features/settings/diagnosticsModel";
import { runSaveLogs, saveLogsNotice } from "../../features/settings/saveLogs";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";

/** How often the health is read while the window stays open; a focus reads it at once. */
export const HEALTH_POLL_MS = 3 * 60 * 1000;

/** The dedupe key of the one health notice. */
const HEALTH_TOAST_DEDUPE_KEY = "app-health";

/**
 * The notice's words for `attention` (the backend's order, most serious first):
 * the first item's title and line, and the others' titles after it. `null`
 * when nothing needs attention.
 */
export function healthNoticeFor(
  attention: readonly HealthAttention[],
  text: MessageCatalog["diagnostics"],
): { title: string; description: string } | null {
  const words: Record<HealthAttention, { title: string; line: string }> = {
    store_degraded: { title: text.healthNoticeDamagedTitle, line: text.healthNoticeDamaged },
    storage_full: { title: text.healthNoticeFullTitle, line: text.healthNoticeFull },
    subsystem_stopped: { title: text.healthNoticeStoppedTitle, line: text.healthNoticeStopped },
  };
  const [first, ...others] = attention;
  if (first === undefined) return null;
  return {
    title: words[first].title,
    description: [words[first].line, ...others.map((item) => `${words[item].title}.`)].join(" "),
  };
}

/**
 * The app's health notice (R-STORE-8): a lasting warning toast while a store
 * table is damaged, storage is full or a network service stopped retrying,
 * with Save logs. Since R-STORE-3 the store opens with a damaged table and the
 * feature it backs fails closed, so without this the app would look healthy.
 * The health is read at mount, whenever the window gains focus, and every
 * `HEALTH_POLL_MS`. A notice the person closed stays closed until what needs
 * attention changes; one whose cause is gone is taken down. Renders nothing of
 * its own: the toast deck is the one notice region.
 */
export function HealthNotice() {
  const { messages } = useI18n();

  useEffect(() => {
    const text = messages.diagnostics;
    let disposed = false;
    let shown: { key: string; id: string } | null = null;
    let closedKey: string | null = null;
    let reading = false;

    const saveLogs = async () => {
      const result = await runSaveLogs(async () => diagnosticsReport(await readDiagnostics([])), messages.common.fileFilters.text);
      const notice = saveLogsNotice(result, text);
      if (notice !== null) toast.show(notice);
    };

    const apply = (attention: readonly HealthAttention[]) => {
      const key = attention.join(",");
      if (shown !== null && shown.key !== key) {
        toast.dismiss(shown.id);
        shown = null;
      }
      const notice = healthNoticeFor(attention, text);
      if (notice === null || shown !== null || closedKey === key) return;
      const id = toast.show({
        tone: "warning",
        title: notice.title,
        description: notice.description,
        dedupeKey: HEALTH_TOAST_DEDUPE_KEY,
        owner: "app-health",
        action: { label: text.saveLogs, onAction: () => void saveLogs() },
        onDismiss: () => {
          closedKey = key;
          shown = null;
        },
      });
      shown = { key, id };
    };

    const read = () => {
      if (reading) return;
      reading = true;
      getAppHealth()
        .then(
          (health) => {
            if (!disposed) apply(health.attention);
          },
          () => {},
        )
        .finally(() => {
          reading = false;
        });
    };

    read();
    const timer = window.setInterval(read, HEALTH_POLL_MS);
    window.addEventListener("focus", read);
    return () => {
      disposed = true;
      window.clearInterval(timer);
      window.removeEventListener("focus", read);
      if (shown !== null) toast.dismiss(shown.id);
    };
  }, [messages.diagnostics]);

  return null;
}
