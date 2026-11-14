import { useEffect, useState } from "react";

import { countDeviceMessages, type DeviceCleanupWindowMs } from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/commandErrors";
import type { MessageCatalog } from "../../i18n/types";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";
import type { DeviceCleanupChoice } from "./deviceRevoke";
import type { DeviceTarget } from "./deviceModel";

const WINDOWS: readonly DeviceCleanupWindowMs[] = [3_600_000, 86_400_000, 604_800_000];

type CountState = "idle" | "counting" | { failed: string } | number;

/**
 * The revoke dialog's cleanup option: off, or a window whose messages the device sent are deleted
 * everywhere after the revocation. Picking a window counts them first and says how many; the
 * choice lands in `choice`, which the dialog's action reads.
 */
export function DeviceCleanupPicker({
  target,
  choice,
  text,
}: {
  target: DeviceTarget;
  choice: DeviceCleanupChoice;
  text: MessageCatalog["devices"];
}) {
  const [windowMs, setWindowMs] = useState<DeviceCleanupWindowMs | null>(null);
  const [count, setCount] = useState<CountState>("idle");

  useEffect(() => {
    choice.windowMs = windowMs;
    if (windowMs === null) {
      setCount("idle");
      return;
    }
    let current = true;
    setCount("counting");
    countDeviceMessages(target.deviceId, target.deviceGeneration, windowMs).then(
      (value) => current && setCount(value),
      (error: unknown) => current && setCount({ failed: commandErrorCode(error) }),
    );
    return () => {
      current = false;
    };
  }, [choice, target.deviceId, target.deviceGeneration, windowMs]);

  const options = [
    { value: "off", label: text.cleanupOff },
    ...WINDOWS.map((value) => ({ value: String(value), label: text.cleanupWindow(value) })),
  ];

  return (
    <div className="device-cleanup">
      <span className="device-cleanup-label" data-type="body" id="device-cleanup-label">
        {text.cleanupLabel}
      </span>
      <HubSegmented
        aria-labelledby="device-cleanup-label"
        options={options}
        value={windowMs === null ? "off" : String(windowMs)}
        onValueChange={(value) =>
          setWindowMs(WINDOWS.find((candidate) => String(candidate) === value) ?? null)
        }
      />
      {count !== "idle" && (
        <p className="device-cleanup-count" data-type="caption" role="status">
          {count === "counting"
            ? text.cleanupCounting
            : typeof count === "object"
              ? text.error(count.failed)
              : text.cleanupCount(count)}
        </p>
      )}
    </div>
  );
}
