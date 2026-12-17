import { useId, useState, type FormEvent } from "react";

import { renameLocalDevice, type AppSnapshot } from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { MAX_DEVICE_NAME_LENGTH } from "../onboarding/pairingDeviceName";

/** Renames this device; saving blank or choosing reset returns to the computer's name. */
export function RenameDeviceDialog({
  currentName,
  onSnapshot,
  onClose,
  portal,
}: {
  currentName: string;
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
  /** `false`: a static specimen for markup tests, rendered in place, not modal. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.devices;
  const [name, setName] = useState(currentName);
  const [busy, setBusy] = useState(false);
  const formId = useId();
  const fieldId = useId();

  async function save(nextName: string) {
    if (busy) return;
    setBusy(true);
    try {
      const snapshot = await renameLocalDevice(nextName);
      onSnapshot(snapshot);
      onClose();
    } catch (error) {
      toast.show({
        tone: "danger",
        title: text.error(commandErrorCode(error)),
        dedupeKey: "device-rename",
      });
    } finally {
      setBusy(false);
    }
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    void save(name);
  }

  return (
    <HubDialog
      open
      portal={portal}
      onClose={() => {
        if (!busy) onClose();
      }}
      dismissLocked={busy}
      busy={busy}
      size="sm"
      closeLabel={messages.common.close}
      title={text.renameTitle}
      description={text.renameDescription}
      footer={<>
        <div data-scope="dialog" data-part="footer-secondary"
          className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer-secondary"
        >
          <HubButton type="button" variant="secondary" disabled={busy} onClick={() => {
            if (!busy) onClose();
          }}>
            {messages.common.cancel}
          </HubButton>
          <HubButton type="button" variant="secondary" disabled={busy} onClick={() => void save("")}>
            {text.renameReset}
          </HubButton>
        </div>
        <HubButton type="submit" form={formId} variant="primary" state={busy ? "busy" : "idle"} disabled={busy}>
          {messages.common.save}
        </HubButton>
      </>}
    >
      <form id={formId} noValidate onSubmit={submit}>
        <HubField label={text.renameLabel}>
          <HubTextField
            id={fieldId}
            value={name}
            maxLength={MAX_DEVICE_NAME_LENGTH}
            autoComplete="off"
            disabled={busy}
            onChange={(event) => setName(event.target.value)}
          />
        </HubField>
      </form>
    </HubDialog>
  );
}
