import { useI18n } from "../../i18n/I18nProvider";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { MAX_DEVICE_NAME_LENGTH } from "./pairingDeviceName";

/** The "Name this device" field shown while this device joins an existing account. */
export function PairingDeviceNameField({
  value,
  onChange,
}: {
  value: string;
  onChange(value: string): void;
}) {
  const { messages } = useI18n();
  return (
    <HubField label={messages.onboarding.deviceNameLabel}>
      <HubTextField
        value={value}
        maxLength={MAX_DEVICE_NAME_LENGTH}
        autoComplete="off"
        onChange={(event) => onChange(event.target.value)}
      />
    </HubField>
  );
}
