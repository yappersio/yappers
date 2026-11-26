import { useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { useSingleFlight } from "../../shared/hooks/singleFlight";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { SettingsGroup, SettingsRow } from "./SettingsPage";
import { runExportLogs, saveLogsNotice } from "./saveLogs";

export function SettingsExportLogs() {
  const { messages, locale } = useI18n();
  const text = messages.settings;
  const [busy, setBusy] = useState(false);
  const exportLogs = useSingleFlight(async () => {
    setBusy(true);
    try {
      const { look } = appliedAppearanceStore.getState().effective;
      const result = await runExportLogs({ look, locale }, messages.common.fileFilters.zip);
      if (result.kind === "saved" || result.kind === "shared") {
        toast.show({ tone: "positive", title: text.logsExported, owner: "save-logs" });
      } else {
        const notice = saveLogsNotice(result, messages.diagnostics);
        if (notice !== null) toast.show(notice);
      }
    } finally {
      setBusy(false);
    }
  });

  return <SettingsGroup>
    <SettingsRow label={text.exportLogs} description={text.exportLogsDescription}>
      <HubButton state={Boolean(busy) ? "busy" : "idle"} onClick={() => void exportLogs()}>{text.exportLogsAction}</HubButton>
    </SettingsRow>
  </SettingsGroup>;
}
