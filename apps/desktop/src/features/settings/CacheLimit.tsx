import { useState } from "react";
import type { ContentResourceSettings } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { formatBytes } from "../../i18n/format";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubNumberField } from "../../shared/ui/primitive/HubNumberField";
import { cacheSizeChoices, customCacheMaximum, UNLIMITED_CACHE_BYTES } from "./contentPolicyModel";

const MB = 1_048_576;
const GB = 1024 * MB;

export function CacheLimit({ label, settings, value, disabled, onChange }: {
  label: string;
  settings: ContentResourceSettings;
  value: number;
  disabled: boolean;
  onChange(bytes: number): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.settings;
  const units = messages.common.units;
  const [unit, setUnit] = useState<number | null>(null);
  const max = customCacheMaximum(settings.freeDiskBytes, settings.ciphertextBytes);
  const options = cacheSizeChoices(value).map((bytes) => ({
    value: String(bytes),
    label: bytes === 0 ? text.cacheSizeNone : bytes === UNLIMITED_CACHE_BYTES
      ? text.cacheSizeUnlimited : formatBytes(bytes, localeTag, units),
  }));
  if (max >= 256 * MB) options.push({ value: "custom", label: text.cacheCustom });
  const editing = unit !== null && value >= 256 * MB && value <= max && value % unit === 0;
  return (
    <div className="storage-prune-actions">
      <HubSelect label={label} labelVisibility="hidden" width="match" disabled={disabled}
        placeholder={label} value={editing ? "custom" : String(value)} options={options}
        onValueChange={(next) => {
          if (next !== "custom") {
            setUnit(null);
            onChange(Number(next));
            return;
          }
          const initial = value >= 256 * MB && value <= max && value % MB === 0 ? value : 256 * MB;
          setUnit(initial % GB === 0 ? GB : MB);
          onChange(initial);
        }} />
      {editing && (
        <>
          <HubNumberField label={text.cacheCustom} disabled={disabled} value={value / unit}
            min={unit === GB ? 1 : 256} max={Math.floor(max / unit)}
            decrementLabel={messages.ui.numberField.decrement} incrementLabel={messages.ui.numberField.increment}
            onCommit={(amount) => onChange(amount * unit)} />
          <HubSelect label={text.cacheUnit} labelVisibility="hidden" placeholder={text.cacheUnit}
            disabled={disabled} value={String(unit)} options={[
              { value: String(MB), label: units.mebibyte },
              { value: String(GB), label: units.gibibyte, disabled: max < GB },
            ]} onValueChange={(next) => {
              const scale = Number(next);
              setUnit(scale);
              onChange(Math.max(1, Math.floor(value / scale)) * scale);
            }} />
        </>
      )}
    </div>
  );
}
