import { useEffect, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { SettingsGroup, SettingsResult } from "./SettingsPage";
import { exportAccountBackup, type AccountExportResult } from "./accountStateExport";

export function SettingsAccountBackupGroup({ accountId }: { accountId: string }) {
  const { messages, preference } = useI18n();
  const text = messages.settings;
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<AccountExportResult | null>(null);
  const generation = useRef(0);
  useEffect(() => {
    generation.current += 1;
    setPassword(""); setResult(null); setBusy(false);
    return () => { generation.current += 1; };
  }, [accountId]);
  async function exportBackup() {
    const own = generation.current;
    setBusy(true); setResult(null);
    const secret = password; setPassword("");
    const next = await exportAccountBackup(accountId, preference, secret);
    if (generation.current !== own) return;
    setResult(next); setBusy(false);
  }
  return <SettingsGroup title={text.accountBackupTitle} description={text.accountBackupWarning}>
    <HubField label={text.accountBackupPassword} description={text.accountBackupPasswordHint}>
      <HubSecretField value={password} onChange={event => setPassword(event.target.value)} autoComplete="current-password"
        maxLength={1024} disabled={busy} revealLabel={text.accountBackupRevealPassword} />
    </HubField>
    <HubButton onClick={() => void exportBackup()} disabled={busy}>{busy ? text.accountBackupSaving : text.accountBackupExport}</HubButton>
    {result?.kind === "saved" && <SettingsResult tone={result.durable ? "success" : "warning"}>
      {result.durable ? text.accountBackupSaved(result.destination) : text.accountBackupDurabilityUnconfirmed(result.destination)}
    </SettingsResult>}
    {result?.kind === "failed" && <SettingsResult tone="error">{text.accountBackupFailed(result.code)}</SettingsResult>}
  </SettingsGroup>;
}
