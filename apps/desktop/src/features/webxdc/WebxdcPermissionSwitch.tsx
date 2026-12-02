// App info's permission switch (2026-11-29): a Yapp that declares `notifications` shows whether its
// reminders are allowed on this device, and the person turns them on or off here. Off (a revoke)
// deletes its waiting reminders in the host. While the Settings switch is off the row says so and
// keeps the Yapp's own answer untouched.

import { useEffect, useState } from "react";

import {
  answerWebxdcPermission,
  webxdcManifest,
  webxdcPermissions,
  type YappPermissions,
} from "../../bridge/webxdcBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

/** The switch's state from the host's answer: on only when granted. */
export function permissionSwitchChecked(state: YappPermissions["notifications"]): boolean {
  return state === "granted";
}

export function WebxdcPermissionSwitch({ instance, bundleHash }: { instance: string; bundleHash: string }) {
  const { messages } = useI18n();
  const text = messages.webxdc;
  const [declared, setDeclared] = useState(false);
  const [state, setState] = useState<YappPermissions | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    setDeclared(false);
    setState(null);
    void webxdcManifest(instance, bundleHash)
      .then(async (manifest) => {
        if (!live || !manifest.permissions.includes("notifications")) return;
        const next = await webxdcPermissions(bundleHash);
        if (!live) return;
        setDeclared(true);
        setState(next);
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [instance, bundleHash]);

  if (!declared || state === null) return null;
  const part = {
    "data-scope": "webxdc-info",
    "data-part": "permissions",
    className: "hub-has-scope hub-scope-webxdc-info hub-has-part hub-part-permissions",
  } as const;
  if (state.notifications === "off") {
    return <div {...part}><HubCallout tone="info">{text.infoNotificationsOff}</HubCallout></div>;
  }
  return (
    <div {...part}><HubSwitch
      checked={permissionSwitchChecked(state.notifications)}
      busy={busy}
      label={text.infoNotificationsSwitch}
      onCheckedChange={(allow) => {
        setBusy(true);
        void answerWebxdcPermission(bundleHash, "notifications", allow)
          .then(setState, () => undefined)
          .finally(() => setBusy(false));
      }}
    /></div>
  );
}
