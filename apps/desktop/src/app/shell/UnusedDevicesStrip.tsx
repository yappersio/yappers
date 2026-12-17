// #34: a strip over the stage on every route while one of the account's other devices is unused
// (not seen for 14 days; a restored device's "not seen since the restore" signal belongs only to
// the restore step): it says the real effect (until it is removed it can still read new messages),
// with Review (the Devices page) and "I still use it", which silences each named device for 30
// days. A device without the account's recovery words is told where the removal is done.

import { useEffect, useState } from "react";
import { useNavigate } from "react-router";

import { keepUnusedDevice } from "../../bridge/backend";
import { productLocationState, productRoutePaths } from "../router/routeDescriptors";
import { StageNoticeSlot } from "./RegionSlots";
import { useStageNotices } from "./StageFrame";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { unusedDevices } from "../../features/restore/restoreModel";

export function UnusedDevicesStrip({ accountId, inline = false }: {
  accountId: string;
  /** In place (a phone's shell), not in the stage's notice slot. */
  inline?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.devices.restore;
  const navigate = useNavigate();
  // #66: the same live source as the restore's "Remove unused devices" notice: this account's
  // devices, by device and generation.
  const account = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      && state.loadState.snapshot.account.accountId === accountId ? state.loadState.snapshot.account : null);
  const [kept, setKept] = useState<ReadonlySet<string>>(() => new Set());
  const key = (device: { deviceId: string; deviceGeneration: number }) => `${device.deviceId}:${device.deviceGeneration}`;
  const unused = account === null ? [] : unusedDevices(account.devices.items).filter((device) => !kept.has(key(device)));
  const shown = unused.length > 0;
  useStageNotices(shown && !inline);
  useEffect(() => setKept(new Set()), [accountId]);
  if (!shown || account === null) return null;

  function keep() {
    setKept((current) => new Set([...current, ...unused.map(key)]));
    for (const device of unused) void keepUnusedDevice(device.deviceId, device.deviceGeneration).catch(() => undefined);
  }

  const strip = (
    <div data-scope="unused-devices" data-part="root" role="status"
      className="hub-has-scope hub-scope-unused-devices hub-has-part hub-part-root">
      <p data-scope="unused-devices" data-part="text" className="hub-has-scope hub-scope-unused-devices hub-has-part hub-part-text">
        {text.unused(unused.length)}{account.isAdmin ? null : ` ${text.unusedWhere}`}
      </p>
      <span data-scope="unused-devices" data-part="actions" className="hub-has-scope hub-scope-unused-devices hub-has-part hub-part-actions">
        <HubButton variant="secondary" size="sm" onClick={keep}>{text.stillUse(unused.length)}</HubButton>
        <HubButton variant="primary" size="sm"
          onClick={() => void navigate(productRoutePaths.devices, { state: productLocationState(accountId) })}>{text.review}</HubButton>
      </span>
    </div>
  );
  return inline ? strip : <StageNoticeSlot>{strip}</StageNoticeSlot>;
}
