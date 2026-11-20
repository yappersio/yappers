import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { useScreenShareCapabilities } from "../screenShare/useScreenShare";

import {
  cameraChoiceStore,
  namesHidden,
  useCameraChoice,
  useVideoInputs,
  videoInputName,
  videoInputStore,
  type VideoInputsSnapshot,
} from "./videoDevices";

/** The value of "System default"; a real device id is never empty. */
const SYSTEM_DEFAULT = "";

/**
 * The camera a call sends (Settings > Voice & video, and the voice settings popover): "System
 * default" or one of the computer's video devices, virtual ones such as OBS Virtual Camera
 * included. Shown where this device sends a camera at all.
 */
export function CameraDeviceSelect() {
  const capabilities = useScreenShareCapabilities();
  const devices = useVideoInputs();
  const chosen = useCameraChoice();
  if (capabilities?.cameraPreset == null) return null;
  return (
    <CameraDeviceSelectView
      devices={devices}
      chosen={chosen}
      onChange={cameraChoiceStore.set}
      onOpen={() => void videoInputStore.unlockNames()}
    />
  );
}

/** The select itself, presentational so it renders without the stores. */
export function CameraDeviceSelectView({
  devices,
  chosen,
  onChange,
  onOpen,
}: {
  devices: VideoInputsSnapshot;
  chosen: string | null;
  onChange(deviceId: string | null): void;
  /** The list opened while the webview hides the devices' names: ask for the camera once. */
  onOpen(): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const hidden = namesHidden(devices);
  const inputs = devices.inputs ?? [];
  const options: SelectOption[] = [
    { value: SYSTEM_DEFAULT, label: text.systemDefault },
    ...inputs.map((input, index) => ({
      value: input.deviceId,
      label: videoInputName(input, index, messages.screenShare.deviceUnnamed),
    })),
  ];
  const stale =
    chosen !== null &&
    devices.inputs !== null &&
    !hidden &&
    !inputs.some((input) => input.deviceId === chosen);
  return (
    <HubSelect
      label={text.cameraDevice}
      value={chosen ?? SYSTEM_DEFAULT}
      options={options}
      placeholder={text.systemDefault}
      size="sm"
      width="match"
      loading={devices.inputs === null}
      loadingLabel={text.devicesLoading}
      stale={
        stale
          ? { label: text.unavailableDevice, description: text.unavailableDeviceHint }
          : undefined
      }
      onOpenChange={(open) => {
        if (open && hidden) onOpen();
      }}
      onValueChange={(value) => onChange(value === SYSTEM_DEFAULT ? null : value)}
    />
  );
}
