import { useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { useSingleFlight } from "../../shared/hooks/singleFlight";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { diagnosticsReport, readDiagnostics } from "./diagnosticsModel";
import { runSaveLogs, saveLogsNotice } from "./saveLogs";

/** Available before the account opens. Diagnostics that need it report their own failures. */
export function SaveLogsButton() {
  const { messages } = useI18n();
  const [saving, setSaving] = useState(false);
  const saveLogs = useSingleFlight(async () => {
    setSaving(true);
    try {
      const result = await runSaveLogs(
        async () => diagnosticsReport(await readDiagnostics([])),
        messages.common.fileFilters.text,
      );
      const notice = saveLogsNotice(result, messages.diagnostics);
      if (notice !== null) toast.show(notice);
    } finally {
      setSaving(false);
    }
  });
  return (
    <HubButton type="button" variant="secondary" size="lg"
      state={saving ? "busy" : "idle"} onClick={() => void saveLogs()}>
      {messages.diagnostics.saveLogs}
    </HubButton>
  );
}
