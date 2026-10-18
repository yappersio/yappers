import { useEffect, useRef, useState } from "react";
import { getPushSettings, listenForPushSettings, setPushSettings, type PushSettings } from "../../bridge/pushSettingsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { toast } from "../../shared/ui/overlay/toast";
import { SettingsGroup } from "./SettingsPage";
import { createPushFeedback, type PushFeedback } from "./pushFeedback";

/** Mounted only on mobile. A queued write never disables the opposite choice. */
export function SettingsPushGroup() {
  const { messages } = useI18n();
  const text = messages.notifications;
  const [settings, setSettings] = useState<PushSettings | null>(null);
  const [desired, setDesired] = useState<boolean | null>(null);
  const generation = useRef(0), lifetime = useRef(0), mounted = useRef(false), queue = useRef(Promise.resolve());
  const feedback = useRef(createPushFeedback());
  const show = (result: PushFeedback | null) => {
    if (result === null) return;
    toast.show({ tone: result === "failed" ? "danger" : result === "pending" || result === "unsupported" ? "info" : "positive",
      title: { pending: text.pushPending, enabled: text.pushEnabled, disabled: text.pushDisabled,
        unsupported: text.pushUnsupported, failed: text.pushFailed }[result], owner: "push-settings" });
  };
  const apply = (value: PushSettings) => {
    setSettings(previous => previous === null || value.revision >= previous.revision ? value : previous);
    show(feedback.current.observe(value));
  };

  useEffect(() => {
    mounted.current = true;
    const owner = ++lifetime.current, read = generation.current;
    let unlisten: (() => void) | undefined;
    void getPushSettings().then(value => {
      if (owner === lifetime.current && read === generation.current) apply(value);
    }).catch(() => { if (owner === lifetime.current && read === generation.current) toast.show({ tone: "danger", title: text.pushFailed, owner: "push-settings" }); });
    void listenForPushSettings(value => { if (owner === lifetime.current) apply(value); })
      .then(stop => { if (owner !== lifetime.current) stop(); else unlisten = stop; })
      .catch(() => { /* The get/set commands still supply the current preference. */ });
    return () => { mounted.current = false; lifetime.current += 1; unlisten?.(); };
  }, [text.pushFailed]);

  function change(enabled: boolean) {
    const request = feedback.current.begin(enabled);
    generation.current = request;
    setDesired(enabled);
    queue.current = queue.current.catch(() => {}).then(async () => {
      try {
        const value = await setPushSettings(enabled);
        if (!mounted.current) return;
        apply(value);
        if (request === generation.current) {
          setDesired(null);
          show(feedback.current.acknowledge(request, value));
        }
      } catch {
        if (mounted.current && request === generation.current) {
          setDesired(null); show(feedback.current.fail(request));
        }
      }
    });
  }
  return <SettingsGroup>
    <HubSwitch checked={desired ?? settings?.enabled ?? false} onCheckedChange={change}
      label={text.pushLabel} description={<>{text.pushHint}{settings?.defaultReason === "privacy" && <><br />{text.pushPrivacy}</>}</>} />
    {settings?.state === "unsupported" && <p data-scope="settings-page" data-part="note" data-type="caption"
      className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note">{text.pushUnsupported}</p>}
  </SettingsGroup>;
}
